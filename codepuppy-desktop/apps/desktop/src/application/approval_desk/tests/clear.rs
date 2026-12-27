//! The user clears all his data while connections come and go that he was not asked about. What was known of them, on the
//! disk or only here, goes with it, and none of it comes back.

use std::sync::mpsc;

use codepuppy_storage::io::WriteHardening;

use super::press::{may, stores_of};
use super::*;
use crate::composition::egress::EngineEgress;

/// Lets a write go on only as the test says.
struct Slow {
    begun: mpsc::Sender<()>,
    goes_on: Mutex<mpsc::Receiver<()>>,
}

impl WriteHardening for Slow {
    fn restrict_to_owner(&self, _: &Path) -> std::io::Result<()> {
        self.begun.send(()).ok();
        lock(&self.goes_on).recv().ok();
        Ok(())
    }

    fn sync_directory(&self, _: &Path) -> std::io::Result<()> {
        Ok(())
    }
}

fn log_of(egress: &Egress) -> &Path {
    egress.desk.documents.path(PolicyDocument::EgressPasses)
}

/// As the clear does once nothing is allowed any more.
fn remove(log: &Path) {
    run_tool("/bin/rm", &["-f", &log.to_string_lossy()], &std::env::temp_dir());
}

/// A connection to `host` that is let through without a question, before it goes there.
fn judged(egress: &Egress, host: &str) -> (Arc<dyn EgressDecisionPort>, EgressTarget) {
    egress.desk.set_pass_basis(T1.engine_generation, Some(passes_for("ses_a", 1)));
    let (connection, target) = (egress.gate().of_one().unwrap(), to(host, 443));
    let context = EgressRequestContext { lease: egress.lease, fence: T1 };
    assert_eq!(connection.decide(&context, &target), EgressDecision::AllowPublic);
    (connection, target)
}

/// What the settings list: the hosts, and whether something is not saved.
fn listed(egress: &Egress) -> (Vec<String>, bool) {
    let listing = egress.desk.listing();
    (listing.passes.into_iter().map(|pass| pass.host).collect(), listing.is_unsaved)
}

#[test]
fn nothing_that_passed_before_a_clear_comes_back_after_it() {
    let root = TestRoot::new("clear");
    let ((documents, disk), _) = stores_of(&root);
    let egress = Egress::over(root, documents);
    let mut cards = egress.cards();
    let waiting = egress.connect(&to("asked.example.net", 443));
    egress.held(1);
    egress.follow(&mut cards);
    let card = cards.pending()[0].presented();
    let always =
        ApprovalChoice::Always { project: ProjectId::new("prj_1").unwrap(), workspace_key: "wsp_1".to_owned() };
    egress.answer(&mut cards, &card, always).unwrap();
    assert_eq!(waiting.join().unwrap(), ALLOWED);

    let (first, target) = judged(&egress, "first.example.com");
    let number = first.let_through(&target, FarEnd::Seen).unwrap();
    assert_eq!(listed(&egress), (vec!["first.example.com".to_owned()], false));
    // From here on the disk takes neither a line nor that a site is gone.
    may("400", log_of(&egress));
    disk.fills();
    let (second, target) = judged(&egress, "second.example.com");
    second.let_through(&target, FarEnd::Seen).unwrap();
    let (third, target) = judged(&egress, "third.example.com");
    assert_eq!(listed(&egress), (vec!["first.example.com".to_owned(), "second.example.com".to_owned()], true));

    EngineEgress::new(Arc::clone(&egress.proxy), Some(egress.desk.clone())).reset();
    remove(log_of(&egress));
    disk.recovers();
    assert_eq!(egress.desk.listing(), sites::EgressListing::default());

    // The first connected only now, and the name of the third was only found now.
    first.dialled(number, Ok(()));
    assert_eq!(third.let_through(&target, FarEnd::Seen), None);
    assert_eq!(egress.desk.listing(), sites::EgressListing::default());
    let (next, target) = judged(&egress, "next.example.com");
    let number = next.let_through(&target, FarEnd::Seen).unwrap();
    next.dialled(number, Ok(()));
    assert_eq!(listed(&egress), (vec!["next.example.com".to_owned()], false));
    assert_eq!(egress.desk.documents.egress_passes().map(|passes| passes.len()), Ok(1), "it is on the disk");
}

/// A line is being written as the user clears his data. The files are removed once that is over, not before it.
#[test]
fn a_line_that_is_being_written_goes_with_the_files() {
    let root = TestRoot::new("clear-writing");
    let ((begun, has_begun), (go_on, goes_on)) = (mpsc::channel(), mpsc::channel());
    let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root.path.clone()).unwrap() };
    let layout = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap().layout;
    let slow = Arc::new(Slow { begun, goes_on: Mutex::new(goes_on) });
    let egress = Egress::over(root, PolicyJsonStores::new(&layout, slow));
    let (connection, target) = judged(&egress, "first.example.com");
    std::thread::scope(|threads| {
        threads.spawn(|| connection.let_through(&target, FarEnd::Seen));
        has_begun.recv().unwrap();
        let (cleared, is_cleared) = mpsc::channel();
        let clear = || {
            egress.desk.clear_this_run();
            remove(log_of(&egress));
        };
        threads.spawn(move || {
            clear();
            cleared.send(()).ok();
        });
        // A clear that does not wait is over by then.
        is_cleared.recv_timeout(Duration::from_millis(100)).ok();
        go_on.send(()).unwrap();
    });
    assert_eq!(egress.desk.listing(), sites::EgressListing::default());
}
