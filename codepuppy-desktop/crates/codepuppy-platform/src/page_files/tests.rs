use std::cell::RefCell;
use std::os::unix::fs::symlink;
use std::process;
use std::sync::atomic::{AtomicU32, Ordering};

use codepuppy_preview::{
    NotDrawn, PageFault, PageMeasure, PagePort, PageReceipt, PageSize, PageTrouble, PageUse, PagesUnderWay, Picture,
    SealedPage, UnseenPage,
};

use super::*;

const WORK: &str = ".document-output";

/// A project with a page, and a folder beside it that is none of its business. The project is named by a link.
struct Disk {
    root: PathBuf,
    project: PathBuf,
    named: PathBuf,
}

impl Drop for Disk {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).ok();
    }
}

impl Disk {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("cp-page-files-{}-{}", process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let root = std::env::temp_dir().join(name);
        for folder in ["project/art", "outside"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        let root = real(&root).unwrap();
        let (project, named) = (root.join("project"), root.join("named"));
        symlink(&project, &named).unwrap();
        fs::write(project.join("art/poster.html"), "<p>").unwrap();
        fs::write(root.join("outside/secret.json"), "{}").unwrap();
        Self { root, project, named }
    }

    fn order(&self, source: &str, target: Option<&str>) -> PageOrder {
        let path = |name: &str| self.named.join(name).to_str().unwrap().to_owned();
        PageOrder {
            check: "chk_1".into(),
            revision: 1,
            is_for: if target.is_some() { PageUse::Design } else { PageUse::Html },
            source: path(source),
            source_digest: Sha256Digest::hash_bytes(b"<p>"),
            target: target.map(path),
            viewport: None,
        }
    }

    fn files<'a>(&self, order: &PageOrder, may_write: &'a dyn Fn(&Path) -> bool) -> PageRequestFiles<'a> {
        PageRequestFiles::new(self.named.to_str().unwrap(), order, [WORK, "job"], may_write).unwrap()
    }

    fn write(&self, name: &str, what: &str) {
        fs::write(self.project.join(name), what).unwrap();
    }

    /// What is in the folder `name` of the project.
    fn names(&self, name: &str) -> Vec<String> {
        let mut names: Vec<_> = own_files::entries(&self.project.join(name)).into_iter().map(|at| at.name).collect();
        names.sort();
        names
    }
}

#[test]
fn a_design_is_in_its_place_and_its_pictures_in_a_folder_of_their_own() {
    let disk = Disk::new();
    let order = disk.order("art/poster.html", Some("art/poster.PNG"));
    fs::write(disk.project.join("art/poster.PNG"), "the one before").unwrap();
    let asked = RefCell::new(Vec::new());
    let may_write = |path: &Path| {
        asked.borrow_mut().push(path.strip_prefix(&disk.project).unwrap().to_str().unwrap().to_owned());
        true
    };
    let files = disk.files(&order, &may_write);
    assert_eq!(files.source().unwrap(), b"<p>");
    files.prepare().unwrap();
    assert_eq!(files.put_design(b"pixels", &|| true), Ok(Sha256Digest::hash_bytes(b"pixels")));
    assert_eq!(fs::read(disk.project.join("art/poster.PNG")).unwrap(), b"pixels");
    assert_eq!(disk.names("art"), ["poster.PNG", "poster.html"], "nothing else is left there");
    // It is said to be where the engine knows the project, for that is where it looks.
    let path = files.put("1.png", b"pixels").unwrap();
    assert_eq!(Path::new(&path), disk.named.join(".document-output/chk_1/1/job/1.png"));
    assert_eq!(disk.names(".document-output/chk_1/1/job"), ["1.png"]);
    let job = ".document-output/chk_1/1/job";
    assert_eq!(*asked.borrow(), [WORK, job, "art/.job.png", "art/poster.PNG"], "the engine is asked for each of them");

    // Nobody waits for it any more: what was there before stays.
    fs::write(disk.project.join("art/poster.PNG"), "the one before").unwrap();
    assert!(files.put_design(b"others", &|| false).is_err());
    assert_eq!(fs::read(disk.project.join("art/poster.PNG")).unwrap(), b"the one before");
    assert_eq!(disk.names("art"), ["poster.PNG", "poster.html"]);
}

/// A small page, and what happens once its picture is taken and before that is handed on.
struct Meanwhile<'a>(&'a (dyn Fn() + Sync));

impl PagePort for Meanwhile<'_> {
    fn version(&self) -> String {
        "621.1".into()
    }

    fn open_unseen<'a>(&'a self, _: SealedPage) -> Result<Box<dyn UnseenPage + 'a>, PageTrouble> {
        Ok(Box::new(Meanwhile(self.0)))
    }
}

impl UnseenPage for Meanwhile<'_> {
    fn measured(&mut self) -> Result<PageMeasure, PageTrouble> {
        Ok(PageMeasure { width: 4.0, height: 1000.0, canvas: [Some(4.0), Some(3.0)], undrawn: 0 })
    }

    fn canvas(&mut self, canvas: PageSize) -> Result<Picture, PageTrouble> {
        self.piece(0, canvas)
    }

    fn piece(&mut self, _: u32, PageSize { width, height }: PageSize) -> Result<Picture, PageTrouble> {
        (self.0)();
        Ok(Picture { width, height, rgba: vec![255; (width * height * 4) as usize].into() })
    }

    fn blocked(&mut self) -> Result<Vec<String>, PageTrouble> {
        Ok(Vec::new())
    }
}

/// Has the page of `order` drawn into `disk`, while `happens`.
fn drawn(
    disk: &Disk,
    order: &PageOrder,
    may_write: &dyn Fn(&Path) -> bool,
    happens: &(dyn Fn() + Sync),
) -> Result<PageReceipt, NotDrawn> {
    let files = disk.files(order, may_write);
    PagesUnderWay::default().draw(1, (order, "job"), &files, files.beside(), Some(&Meanwhile(happens)))
}

#[test]
fn a_picture_of_an_earlier_page_takes_the_place_of_no_newer_one() {
    let [page, target] = ["art/poster.html", "art/poster.png"];
    let there = |disk: &Disk| fs::read_to_string(disk.project.join(target)).unwrap();
    let newer = |disk: &Disk| {
        disk.write(page, "<p>2");
        disk.write(target, "the picture of 2");
    };
    // While the picture is taken, and as late as it is about to be finished beside its place.
    for (is_late, lay) in
        [(false, None), (false, Some("the picture of 0")), (true, None), (true, Some("the picture of 0"))]
    {
        let disk = Disk::new();
        lay.iter().for_each(|lay| disk.write(target, lay));
        let may_write = |path: &Path| {
            if is_late && path.ends_with(".job.png") {
                newer(&disk);
            }
            true
        };
        let happens = || {
            if !is_late {
                newer(&disk);
            }
        };
        let refused = drawn(&disk, &disk.order(page, Some(target)), &may_write, &happens).unwrap_err();
        assert_eq!(there(&disk), "the picture of 2", "late: {is_late}, before: {lay:?}");
        assert_eq!((refused.fault, refused.artifact), (PageFault::SourceChanged, None));
        assert_eq!(disk.names("art"), ["poster.html", "poster.png"], "nothing of it is left beside its place");
        assert!(!disk.project.join(WORK).exists(), "nor in a folder of its own");
    }
}

#[test]
fn a_design_replaces_what_lay_there_from_the_beginning_and_nothing_newer() {
    let [page, target] = ["art/poster.html", "art/poster.png"];
    let disk = Disk::new();
    let order = disk.order(page, Some(target));
    disk.write(target, "the picture of 0");
    // Another program made one of the same page meanwhile.
    let refused = drawn(&disk, &order, &|_| true, &|| disk.write(target, "of another hand")).unwrap_err();
    assert_eq!(fs::read(disk.project.join(target)).unwrap(), b"of another hand");
    assert_eq!((refused.fault, refused.artifact), (PageFault::SourceChanged, None));
    assert!(!disk.project.join(WORK).exists());

    let receipt = drawn(&disk, &order, &|_| true, &|| {}).unwrap();
    let there = fs::read(disk.project.join(target)).unwrap();
    assert_eq!(Sha256Digest::hash_bytes(&there), receipt.artifact.artifact_sha256);
    assert_eq!(disk.names(".document-output/chk_1/1/job"), ["1.png", "receipt.json"]);
    assert_eq!(disk.names("art"), ["poster.html", "poster.png"]);
    // Nothing is lost where it was taken away meanwhile.
    drawn(&disk, &order, &|_| true, &|| fs::remove_file(disk.project.join(target)).unwrap()).unwrap();
    assert_eq!(fs::read(disk.project.join(target)).unwrap(), there);
    // A link in that place is replaced itself, and not what it leads to.
    fs::remove_file(disk.project.join(target)).unwrap();
    symlink(disk.root.join("outside/secret.json"), disk.project.join(target)).unwrap();
    drawn(&disk, &order, &|_| true, &|| {}).unwrap();
    assert_eq!(fs::read(disk.project.join(target)).unwrap(), there);
    assert_eq!(fs::read(disk.root.join("outside/secret.json")).unwrap(), b"{}");
}

#[test]
fn nobody_finds_a_picture_of_a_page_that_changed_while_it_was_looked_at() {
    let disk = Disk::new();
    let order = disk.order("art/poster.html", None);
    let refused = drawn(&disk, &order, &|_| true, &|| disk.write("art/poster.html", "<p>2")).unwrap_err();
    assert_eq!(refused.fault, PageFault::SourceChanged);
    assert!(!disk.project.join(WORK).exists());

    disk.write("art/poster.html", "<p>");
    assert_eq!(drawn(&disk, &order, &|_| true, &|| {}).unwrap().page_count, 2);
    assert_eq!(disk.names(".document-output/chk_1/1/job"), ["1.png", "2.png", "receipt.json"]);
}

#[test]
fn nothing_is_written_where_the_engine_may_not_write_itself() {
    let disk = Disk::new();
    let order = disk.order("art/poster.html", Some("art/poster.png"));
    for (closed, said) in [
        (WORK, "document work root is a protected location"),
        (".document-output/chk_1/1/job", "document job directory is a protected location"),
    ] {
        let may_write = |path: &Path| path != disk.project.join(closed);
        assert_eq!(disk.files(&order, &may_write).prepare(), Err(said.into()));
        assert!(!disk.project.join(WORK).exists(), "{closed}");
    }
    for closed in ["art/poster.png", "art/.job.png"] {
        let may_write = |path: &Path| path != disk.project.join(closed);
        let files = disk.files(&order, &may_write);
        files.prepare().unwrap();
        assert_eq!(files.put_design(b"x", &|| true), Err("design PNG target is a protected location".into()));
        assert_eq!(disk.names("art"), ["poster.html"], "{closed}");
    }
}

#[test]
fn no_link_leads_out_of_the_project() {
    let disk = Disk::new();
    let outside = disk.root.join("outside");
    let page = "art/poster.html";
    symlink(&outside, disk.project.join("elsewhere")).unwrap();
    symlink(disk.project.join(page), disk.project.join("art/link.html")).unwrap();
    symlink(outside.join("secret.json"), disk.project.join("art/link.json")).unwrap();
    let may_write = |_: &Path| true;
    for target in ["elsewhere/a.png", "../outside/a.png", "art/poster.jpg", "missing/a.png"] {
        assert!(disk.files(&disk.order(page, Some(target)), &may_write).prepare().is_err(), "{target}");
    }
    // The place was a folder when it was looked at first, and is a link by the time the picture is there.
    let order = disk.order(page, Some("later/a.png"));
    let files = disk.files(&order, &may_write);
    fs::create_dir(disk.project.join("later")).unwrap();
    files.prepare().unwrap();
    fs::remove_dir(disk.project.join("later")).unwrap();
    symlink(&outside, disk.project.join("later")).unwrap();
    assert!(files.put_design(b"x", &|| true).is_err());
    // So may be the folder of its pictures.
    let order = disk.order(page, None);
    let files = disk.files(&order, &may_write);
    symlink(&outside, disk.project.join(WORK)).unwrap();
    assert!(files.prepare().is_err() && files.put("1.png", b"x").is_err());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1, "only what was there");

    let source = |path: &str| disk.files(&disk.order(path, None), &may_write).source().unwrap_err();
    let said = ["art/link.html", "art", "art/gone.html", "elsewhere/secret.json", "../outside/secret.json"].map(source);
    assert_eq!(said, ["symlink", "not-a-file", "not-found", "escapes-workspace", "invalid-path"]);
}

#[test]
fn a_page_finds_what_lies_beside_it_and_nothing_else() {
    let disk = Disk::new();
    fs::create_dir(disk.project.join("art/图")).unwrap();
    for name in ["art/图/a b.png", "art/run.exe", "beside.png"] {
        fs::write(disk.project.join(name), "x").unwrap();
    }
    symlink(disk.root.join("outside/secret.json"), disk.project.join("art/link.json")).unwrap();
    let beside = disk.files(&disk.order("art/poster.html", None), &|_| true).beside();
    assert_eq!(beside.file("图/a b.png"), Some(("image/png", b"x".to_vec())));
    for none in ["run.exe", "link.json", "../beside.png", "/beside.png", "图", "gone.png", ""] {
        assert_eq!(beside.file(none), None, "{none}");
    }
}
