//! Bounded in-memory cache of opened automation run reports.
//!
//! Each entry is held only while at least one window keeps its holder token alive and while its
//! automation task and run still exist in [`AutomationService`]; LRU caps bound count and memory.

use std::sync::Weak;

use codepuppy_contracts::entities::{AutomationId, PreviewResourceRef};

use crate::AutomationService;

/// Maximum number of opened report texts retained at once.
pub const MAX_CACHED_REPORTS: usize = 32;
/// Maximum total UTF-8 byte length of opened report texts retained at once.
pub const MAX_CACHED_REPORT_BYTES: usize = 8 * 1024 * 1024;

struct KeptReport {
    resource: PreviewResourceRef,
    automation: AutomationId,
    /// Alive as long as at least one window that opened this report stays open.
    holders: Vec<Weak<()>>,
    touched: u64,
    text: String,
}

impl KeptReport {
    fn has_live_holder(&self) -> bool {
        self.holders.iter().any(|holder| holder.strong_count() > 0)
    }

    fn has_source(&self, service: &AutomationService) -> bool {
        if service.task(&self.automation).is_none() {
            return false;
        }
        match &self.resource {
            PreviewResourceRef::RunArtifact { job_id, .. } => service.cloud_run(job_id).is_some(),
            _ => service.run_of_report(&self.resource).is_some(),
        }
    }
}

/// Bounded cache of opened automation report texts; entries leave with their window, task or run.
#[derive(Default)]
pub struct ReportCache {
    entries: Vec<KeptReport>,
    seq: u64,
}

impl ReportCache {
    fn next_touch(&mut self) -> u64 {
        self.seq = self.seq.saturating_add(1);
        self.seq
    }

    /// Returns the cached text for `resource` only while a live window holds it and its task and run remain in `service`.
    pub fn get(&self, resource: &PreviewResourceRef, service: Option<&AutomationService>) -> Option<&str> {
        let service = service?;
        self.entries
            .iter()
            .find(|entry| entry.resource == *resource && entry.has_live_holder() && entry.has_source(service))
            .map(|entry| entry.text.as_str())
    }

    /// Whether `resource` is present and still held by at least one live window.
    pub fn contains_live(&self, resource: &PreviewResourceRef) -> bool {
        self.entries.iter().any(|entry| entry.resource == *resource && entry.has_live_holder())
    }

    /// Attaches an additional window holder to an already-cached report and refreshes its LRU recency.
    pub fn attach(&mut self, resource: &PreviewResourceRef, holder: Weak<()>) -> bool {
        let touch = self.next_touch();
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.resource == *resource) else {
            return false;
        };
        entry.holders.retain(|existing| existing.strong_count() > 0);
        if !entry.holders.iter().any(|existing| existing.ptr_eq(&holder)) {
            entry.holders.push(holder);
        }
        entry.touched = touch;
        true
    }

    /// Stores `text` for `resource` under `automation` with `holder` and enforces the count and byte caps.
    pub fn insert(&mut self, resource: PreviewResourceRef, automation: AutomationId, holder: Weak<()>, text: String) {
        let touch = self.next_touch();
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.resource == resource) {
            entry.automation = automation;
            entry.text = text;
            entry.touched = touch;
            entry.holders.retain(|existing| existing.strong_count() > 0);
            if !entry.holders.iter().any(|existing| existing.ptr_eq(&holder)) {
                entry.holders.push(holder);
            }
        } else {
            self.entries.push(KeptReport { resource, automation, holders: vec![holder], touched: touch, text });
        }
        self.enforce_bounds();
    }

    /// Drops entries whose opening windows all closed, whose task was deleted, or whose run left `service`.
    pub fn prune(&mut self, service: Option<&AutomationService>) {
        let Some(service) = service else {
            self.entries.clear();
            return;
        };
        self.entries.retain_mut(|entry| {
            entry.holders.retain(|holder| holder.strong_count() > 0);
            !entry.holders.is_empty() && entry.has_source(service)
        });
    }

    /// Clears all cached reports (e.g. after clearing the data root).
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    fn enforce_bounds(&mut self) {
        let total_bytes = |entries: &[KeptReport]| entries.iter().map(|entry| entry.text.len()).sum::<usize>();
        while self.entries.len() > MAX_CACHED_REPORTS
            || (self.entries.len() > 1 && total_bytes(&self.entries) > MAX_CACHED_REPORT_BYTES)
        {
            let Some((oldest, _)) = self.entries.iter().enumerate().min_by_key(|(_, entry)| entry.touched) else {
                break;
            };
            self.entries.swap_remove(oldest);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::Arc;

    use codepuppy_contracts::entities::{MessageId, PartId};

    use super::*;

    fn rich(n: usize) -> PreviewResourceRef {
        PreviewResourceRef::RichBlock {
            message_id: MessageId::new(format!("msg_{n}")).unwrap(),
            part_id: PartId::new(format!("msg_{n}:text:0")).unwrap(),
        }
    }

    #[test]
    fn report_cache_bounds_entries_by_lru_and_drops_when_holders_go() {
        let task = AutomationId::new("auto_bound").unwrap();
        let mut cache = ReportCache::default();
        let mut tokens = Vec::new();
        for idx in 0..=MAX_CACHED_REPORTS {
            let token = Arc::new(());
            cache.insert(rich(idx), task.clone(), Arc::downgrade(&token), format!("body-{idx}"));
            tokens.push(token);
        }
        assert!(!cache.contains_live(&rich(0)), "oldest report evicted at count cap");
        assert!(cache.contains_live(&rich(MAX_CACHED_REPORTS)));

        // Dropping every holder makes entries immediately dead.
        tokens.clear();
        assert!(!cache.contains_live(&rich(MAX_CACHED_REPORTS)));

        // Byte cap evicts older large reports while keeping the newest.
        let big = "x".repeat(MAX_CACHED_REPORT_BYTES / 2 + 1024);
        let t1 = Arc::new(());
        let t2 = Arc::new(());
        cache.clear();
        cache.insert(rich(100), task.clone(), Arc::downgrade(&t1), big.clone());
        cache.insert(rich(101), task, Arc::downgrade(&t2), big);
        assert!(!cache.contains_live(&rich(100)), "older entry evicted at byte cap");
        assert!(cache.contains_live(&rich(101)));
    }
}
