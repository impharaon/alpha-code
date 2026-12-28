//! The slides of a presentation, drawn by the office program in the fence of the engine: its extension runs the program
//! (`DOCUMENT_PREVIEW_RPC` of `packages/util/src/codepuppy-document.ts`, `packages/ext/src/document-render.ts`).

use std::path::Path;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::primitives::Sha256Digest;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::EngineConnectionHandle;
use super::history::{at, await_plugins};
use crate::client::EngineRequest;
use crate::session_shapes::text;

/// What is to be drawn, and with what.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SlidesToDraw<'a> {
    pub source_path: &'a Path,
    /// The digest of what is drawn: a file that has changed since is not.
    pub source_sha256: Sha256Digest,
    /// The Python of the installation the engine was started with.
    pub python: &'a Path,
    /// The office program below its folder for documents.
    pub soffice: &'a Path,
}

/// The PDF that was made, as the extension says it. Whoever takes it makes sure of that, and removes its folder.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlidesMade {
    pub job_root: String,
    pub pdf_path: String,
    pub pdf_sha256: Sha256Digest,
}

impl EngineConnectionHandle {
    /// Has the slides of `asked` drawn for `folder`, which may take minutes. `None` when they were not, and when
    /// [`Self::end_slides`] was called with this `name`.
    pub fn draw_slides(&self, name: &str, folder: &CanonicalDirectory, asked: &SlidesToDraw<'_>) -> Option<SlidesMade> {
        let folder = self.directories().to_engine(folder).ok()?;
        let route = ["api", "rpc", "codepuppy.document-preview", "convertPdf"];
        let request = at(EngineRequest::post(&route, &json!({ "input": asked })).lasting(name), Some(&folder));
        let mut answer = self.send(&request).ok()?;
        let body = answer.json::<Value>().unwrap_or_default();
        // One that is still opening the folder did not hear it.
        if answer.status == 400 && text(&body, "type") == Some("rpc.unavailable") {
            await_plugins(self, Some(&folder)).ok()?;
            answer = self.send(&request).ok()?;
        }
        let mut body = answer.json::<Value>().filter(|_| answer.is_success())?;
        let made = body.get_mut("output").map(Value::take)?;
        if text(&made, "status") == Some("converted") { serde_json::from_value(made).ok() } else { None }
    }

    /// Nobody waits any more for the slides that are drawn under `name`: the program is ended.
    pub fn end_slides(&self, name: &str) {
        self.end(name);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::connection::tests::connect;
    use crate::test_support::{LoopbackServer, Reply, eventually};

    const PDF: Sha256Digest = Sha256Digest::from_bytes([0xab; 32]);

    fn folder() -> CanonicalDirectory {
        CanonicalDirectory::new("/work/项目").unwrap()
    }

    fn asked() -> SlidesToDraw<'static> {
        SlidesToDraw {
            source_path: Path::new("/work/项目/deck.pptx"),
            source_sha256: Sha256Digest::from_bytes([1; 32]),
            python: Path::new("/app/python3"),
            soffice: Path::new("/data/libreoffice/soffice"),
        }
    }

    /// As `isConvertPdfResult` takes it.
    fn made() -> Value {
        json!({ "output": {
            "status": "converted", "jobRoot": "/data/jobs/preview-1", "pdfPath": "/data/jobs/preview-1/a.pdf",
            "pdfSha256": PDF.to_hex(),
        } })
    }

    #[test]
    fn slides_are_drawn_in_the_folder_they_are_in_once_it_has_its_plugins() {
        let heard = AtomicU32::new(0);
        let server = LoopbackServer::start(move |request| {
            if request.target.starts_with("/api/plugin") {
                return Reply::Json(200, json!({ "data": [{ "id": "codepuppy" }] }));
            }
            match heard.fetch_add(1, Ordering::SeqCst) {
                0 => Reply::Json(400, json!({ "_tag": "RpcError", "type": "rpc.unavailable", "message": "" })),
                1 => Reply::Json(200, made()),
                2 => Reply::Json(200, json!({ "output": { "status": "failed", "code": "conversion", "detail": "" } })),
                _ => Reply::Json(500, json!({ "_tag": "RpcInternalError" })),
            }
        });
        let (_connections, engine) = connect(&server);
        let there = SlidesMade {
            job_root: String::from("/data/jobs/preview-1"),
            pdf_path: String::from("/data/jobs/preview-1/a.pdf"),
            pdf_sha256: PDF,
        };
        assert_eq!(engine.draw_slides("1", &folder(), &asked()), Some(there));
        let sent = server.requests().pop().unwrap();
        let at = "location%5Bdirectory%5D=%2Fwork%2F%E9%A1%B9%E7%9B%AE";
        assert_eq!(sent.line(), format!("POST /api/rpc/codepuppy.document-preview/convertPdf?{at}"));
        let input = json!({
            "sourcePath": "/work/项目/deck.pptx", "sourceSha256": Sha256Digest::from_bytes([1; 32]).to_hex(),
            "python": "/app/python3", "soffice": "/data/libreoffice/soffice",
        });
        assert_eq!(sent.json(), json!({ "input": input }));
        for what in ["the program failed", "the extension failed"] {
            assert_eq!(engine.draw_slides("1", &folder(), &asked()), None, "{what}");
        }
    }

    /// The program takes as long as it takes, and the user may have gone on by then.
    #[test]
    fn slides_nobody_waits_for_any_more_are_not_drawn_to_the_end() {
        let server = LoopbackServer::start(|_| Reply::Hang);
        let (_connections, engine) = connect(&server);
        let drawing = engine.clone();
        let drawing = std::thread::spawn(move || drawing.draw_slides("1", &folder(), &asked()));
        eventually("it is asked", || !server.requests().is_empty());
        engine.end_slides("1");
        assert_eq!(drawing.join().unwrap(), None);
    }
}
