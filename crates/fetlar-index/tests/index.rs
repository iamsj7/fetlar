//! The index end to end, with synthetic files written by Fetlar's own writers.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use fetlar::write::docx::{DocxOptions, DocxWriter, ParaFormat, RunFormat};
use fetlar::write::xlsx::{RowOptions, SheetOptions, SheetState, XlsxOptions, XlsxWriter};
use fetlar::write::Cell;
use fetlar_index::{search, Error, IndexStore, OpenMode, SearchOptions, SkipReason, UpdateOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

/// A scratch folder with an index folder and a documents folder, removed when dropped.
struct Env {
    root: PathBuf,
    index: PathBuf,
    docs: PathBuf,
}

impl Env {
    fn new() -> Env {
        let root = std::env::temp_dir().join(format!(
            "fetlar-index-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        let docs = root.join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        // Resolve symlinks (macOS /var -> /private/var) so paths compare equal.
        let root = std::fs::canonicalize(&root).unwrap();
        Env {
            index: root.join("idx"),
            docs: root.join("docs"),
            root,
        }
    }

    fn store(&self) -> IndexStore {
        IndexStore::open(&self.index, OpenMode::Create).unwrap()
    }

    /// Open, add the docs folder and index it.
    fn indexed(&self) -> IndexStore {
        let mut s = self.store();
        s.add_folder(&self.docs, Some("docs"), &[]).unwrap();
        s.update(&opts(), None, None).unwrap();
        s
    }

    fn find(&self, q: &str) -> fetlar_index::SearchResults {
        search(&self.index, q, &SearchOptions::default()).unwrap()
    }

    fn names(&self, q: &str) -> Vec<String> {
        self.find(q)
            .files
            .iter()
            .map(|f| {
                Path::new(&f.path)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn opts() -> UpdateOptions {
    UpdateOptions {
        threads: 2,
        ..UpdateOptions::default()
    }
}

fn docx(sections: &[(&str, &[&str])]) -> Vec<u8> {
    let mut w = DocxWriter::new(Vec::new(), DocxOptions::default()).unwrap();
    for (heading, paras) in sections {
        if !heading.is_empty() {
            w.heading(1, heading).unwrap();
        }
        for p in *paras {
            w.text_paragraph(&ParaFormat::new(), p, &RunFormat::new())
                .unwrap();
        }
    }
    w.finish().unwrap()
}

fn xlsx(sheets: &[(&str, bool, &[&[&str]])]) -> Vec<u8> {
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
    for (name, hidden, rows) in sheets {
        let o = if *hidden {
            SheetOptions::new().state(SheetState::Hidden)
        } else {
            SheetOptions::new()
        };
        w.add_sheet(name, o).unwrap();
        for r in *rows {
            w.write_cells(r.iter().map(|c| Cell::Text(c))).unwrap();
        }
    }
    w.finish().unwrap()
}

fn put(dir: &Path, name: &str, data: impl AsRef<[u8]>) -> PathBuf {
    let p = dir.join(name);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&p, data).unwrap();
    p
}

/// Move a file's modified time forward so an update sees it as changed even on a coarse clock.
fn touch_later(p: &Path, secs: u64) {
    let f = std::fs::OpenOptions::new().write(true).open(p).unwrap();
    f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(secs))
        .unwrap();
}

/// A password-protected Office file: an OLE container with an `EncryptedPackage` stream.
fn encrypted() -> Vec<u8> {
    let mut cf = cfb::CompoundFile::create(std::io::Cursor::new(Vec::new())).unwrap();
    cf.create_stream("/EncryptedPackage")
        .unwrap()
        .write_all(b"secret")
        .unwrap();
    cf.into_inner().into_inner()
}

#[test]
fn word_hits_name_the_section() {
    let e = Env::new();
    put(
        &e.docs,
        "contract.docx",
        docx(&[
            ("1 Parties", &["Acme and Beta"]),
            (
                "4.2 Payment terms",
                &["Invoices are payable in net 30 days."],
            ),
        ]),
    );
    e.indexed();
    let r = e.find("payable");
    assert_eq!(r.files.len(), 1);
    let f = &r.files[0];
    assert_eq!(f.kind, "docx");
    assert_eq!(f.hits[0].location, "4.2 Payment terms");
    let h = &f.hits[0];
    assert_eq!(
        &h.snippet[h.highlights[0][0]..h.highlights[0][1]],
        "payable"
    );
    assert!(e.find("zebra").files.is_empty());
}

#[test]
fn arabic_spellings_find_each_other() {
    let e = Env::new();
    put(
        &e.docs,
        "عقد.docx",
        docx(&[(
            "المدة",
            &[
                "مدة العقد ٦٠ يوماً تبدأ من تاريخ التوقيع. المهندس أحمد",
                "Total: 60 units",
            ],
        )]),
    );
    e.indexed();
    for q in [
        "احمد",
        "أحمد",
        "إحمد",
        "60",
        "٦٠",
        "۶۰",
        "المدة",
        "مدة",
        "والمدة",
        "العقد",
        "مُدَّة",
        "مهندس",
        "المهندسون",
    ] {
        assert_eq!(e.names(q), ["عقد.docx"], "query {q}");
    }
    // The snippet keeps the original spelling.
    let r = e.find("احمد");
    let h = &r.files[0].hits[0];
    assert_eq!(&h.snippet[h.highlights[0][0]..h.highlights[0][1]], "أحمد");
    assert!(e.find("خالد").files.is_empty());
}

#[test]
fn spreadsheets_report_sheet_and_matching_row() {
    let e = Env::new();
    put(
        &e.docs,
        "budget.xlsx",
        xlsx(&[
            ("Summary", false, &[&["Item", "Cost"], &["Laptops", "1200"]]),
            (
                "الميزانية",
                false,
                &[&["البند", "المبلغ"], &["الإيجار", "٥٠٠"]],
            ),
            ("Secret", true, &[&["hidden-word", "1"]]),
        ]),
    );
    e.indexed();
    let r = e.find("laptops");
    assert_eq!(r.files[0].hits[0].location, "Sheet: Summary");
    assert!(r.files[0].hits[0].snippet.contains("Laptops | 1200"));
    let r = e.find("ايجار");
    assert_eq!(r.files[0].hits[0].location, "Sheet: الميزانية");
    assert_eq!(e.find("500").files.len(), 1);
    // Hidden sheets are not indexed.
    assert!(e.find("hidden-word").files.is_empty());
    assert!(e.find("hidden").files.is_empty());
}

/// A workbook is read once for text and cell addresses, unless it has a hidden sheet (then the addresses are
/// read the long way): either way the same sheets give the same hits, snippets and cells.
#[test]
fn cell_hits_are_the_same_with_and_without_the_one_pass_read() {
    let rows: &[&[&str]] = &[
        &["Item", "Cost", "Note"],
        &["Laptops", "1200", "needle one"],
        &["", "", ""],
        &["Phones", "800", "needle two"],
    ];
    let e = Env::new();
    put(
        &e.docs,
        "plain.xlsx",
        xlsx(&[("Data", false, rows), ("Other", false, rows)]),
    );
    put(
        &e.docs,
        "withhidden.xlsx",
        xlsx(&[
            ("Data", false, rows),
            ("Other", false, rows),
            ("Gone", true, rows),
        ]),
    );
    e.indexed();
    for q in ["needle", "laptops", "800", "phones"] {
        let r = e.find(q);
        let by = |name: &str| {
            r.files
                .iter()
                .find(|f| f.path.ends_with(name))
                .map(|f| {
                    f.hits
                        .iter()
                        .map(|h| {
                            (
                                h.location.clone(),
                                h.snippet.clone(),
                                h.highlights.clone(),
                                h.cell.clone(),
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        let (a, b) = (by("plain.xlsx"), by("withhidden.xlsx"));
        assert!(!a.is_empty(), "{q}");
        assert_eq!(a, b, "{q}");
        assert!(a.iter().all(|h| h.3.is_some()), "{q}: cells have addresses");
    }
    let r = e.find("laptops");
    let cell = r.files[0].hits[0].cell.as_ref().unwrap();
    assert_eq!(cell.reference, "Data!A2");
}

#[test]
fn hidden_content_is_indexed_only_when_asked() {
    let e = Env::new();
    put(
        &e.docs,
        "b.xlsx",
        xlsx(&[("Open", false, &[&["a"]]), ("Secret", true, &[&["needle"]])]),
    );
    let mut s = e.store();
    s.add_folder(&e.docs, Some("docs"), &[]).unwrap();
    s.update(
        &UpdateOptions {
            hidden: true,
            ..opts()
        },
        None,
        None,
    )
    .unwrap();
    assert_eq!(e.names("needle"), ["b.xlsx"]);
}

#[test]
fn csv_tsv_and_html_are_searchable() {
    let e = Env::new();
    put(&e.docs, "people.csv", "name,city\nSara,Muscat\nعلي,مسقط\n");
    put(&e.docs, "t.tsv", "a\tb\nx\tkeyword\n");
    put(
        &e.docs,
        "page.html",
        "<!doctype html><html><body><h1>Intro</h1><p>hello</p><h2>Deadlines</h2><p>due friday</p></body></html>",
    );
    e.indexed();
    assert_eq!(e.names("muscat"), ["people.csv"]);
    assert_eq!(e.names("مسقط"), ["people.csv"]);
    assert_eq!(e.names("keyword"), ["t.tsv"]);
    let r = e.find("friday");
    assert_eq!(r.files[0].kind, "html");
    assert_eq!(r.files[0].hits[0].location, "Deadlines");
}

#[test]
fn type_filter_limits_results() {
    let e = Env::new();
    put(&e.docs, "a.docx", docx(&[("T", &["shared word"])]));
    put(&e.docs, "b.csv", "x\nshared word\n");
    e.indexed();
    assert_eq!(e.names("shared").len(), 2);
    let r = search(
        &e.index,
        "shared",
        &SearchOptions {
            types: vec!["csv".into()],
            ..SearchOptions::default()
        },
    )
    .unwrap();
    assert_eq!(r.files.len(), 1);
    assert_eq!(r.files[0].kind, "csv");
    let bad = search(
        &e.index,
        "shared",
        &SearchOptions {
            types: vec!["exe".into()],
            ..SearchOptions::default()
        },
    );
    assert!(matches!(bad, Err(Error::Usage(_))));
}

#[test]
fn limit_and_per_file_apply() {
    let e = Env::new();
    for i in 0..5 {
        put(
            &e.docs,
            &format!("f{i}.csv"),
            "x\ncommon\ncommon again\ncommon more\ncommon last\n",
        );
    }
    e.indexed();
    let r = search(
        &e.index,
        "common",
        &SearchOptions {
            limit: 3,
            per_file: 1,
            ..SearchOptions::default()
        },
    )
    .unwrap();
    assert_eq!(r.files.len(), 3);
    assert!(r.files.iter().all(|f| f.hits.len() == 1));
}

#[test]
fn update_is_incremental_edit_add_delete() {
    let e = Env::new();
    let a = put(&e.docs, "a.docx", docx(&[("T", &["alpha content"])]));
    let b = put(&e.docs, "b.docx", docx(&[("T", &["beta content"])]));
    let mut s = e.indexed();
    assert_eq!(e.names("content").len(), 2);

    // Nothing changed: nothing is read again.
    let r = s.update(&opts(), None, None).unwrap();
    assert_eq!((r.added, r.updated, r.removed, r.unchanged), (0, 0, 0, 2));

    // Edit a, add c, delete b.
    std::fs::write(
        &a,
        docx(&[("T", &["gamma replaced the old text entirely"])]),
    )
    .unwrap();
    touch_later(&a, 5);
    put(&e.docs, "c.docx", docx(&[("T", &["delta content"])]));
    std::fs::remove_file(&b).unwrap();
    let r = s.update(&opts(), None, None).unwrap();
    assert_eq!((r.added, r.updated, r.removed, r.unchanged), (1, 1, 1, 0));
    assert!(e.find("alpha").files.is_empty(), "old text is gone");
    assert_eq!(e.names("gamma"), ["a.docx"]);
    assert!(e.find("beta").files.is_empty(), "deleted file is gone");
    assert_eq!(e.names("delta"), ["c.docx"]);
    assert_eq!(s.status().files_indexed, 2);
}

#[test]
fn a_touched_file_with_the_same_content_is_not_read_again() {
    let e = Env::new();
    let a = put(&e.docs, "a.docx", docx(&[("T", &["same text"])]));
    let mut s = e.indexed();
    touch_later(&a, 10);
    let r = s.update(&opts(), None, None).unwrap();
    assert_eq!((r.added, r.updated, r.unchanged), (0, 0, 1));
    assert_eq!(e.names("same"), ["a.docx"]);
}

#[test]
fn a_second_open_sees_what_the_first_wrote() {
    let e = Env::new();
    put(&e.docs, "a.csv", "x\nvalue\n");
    e.indexed();
    let s = IndexStore::open(&e.index, OpenMode::Existing).unwrap();
    assert_eq!(s.status().files_indexed, 1);
    assert_eq!(
        s.search("value", &SearchOptions::default())
            .unwrap()
            .files
            .len(),
        1
    );
}

#[test]
fn default_excludes_and_user_globs() {
    let e = Env::new();
    put(&e.docs, "keep.docx", docx(&[("T", &["needle"])]));
    put(&e.docs, "~$keep.docx", docx(&[("T", &["needle lock"])]));
    put(&e.docs, "node_modules/pkg/x.csv", "a\nneedle\n");
    put(&e.docs, ".git/y.csv", "a\nneedle\n");
    put(&e.docs, "scratch.tmp", "a\nneedle\n");
    put(&e.docs, "old/draft.docx", docx(&[("T", &["needle old"])]));
    put(&e.docs, "backup.bak.csv", "a\nneedle\n");
    let mut s = e.indexed();
    let mut got = e.names("needle");
    got.sort();
    assert_eq!(got, ["backup.bak.csv", "draft.docx", "keep.docx"]);

    // A new exclude removes what is already indexed at the next update.
    s.settings.exclude.push("old".into());
    s.settings.exclude.push("*.bak.csv".into());
    s.save_settings().unwrap();
    let r = s.update(&opts(), None, None).unwrap();
    assert_eq!(r.removed, 2);
    assert_eq!(e.names("needle"), ["keep.docx"]);
    // The setting is in the file for the next run.
    let text = std::fs::read_to_string(e.index.join("fetlar-index.toml")).unwrap();
    assert!(text.contains("*.bak.csv"), "{text}");
}

#[test]
fn types_limit_what_a_folder_indexes() {
    let e = Env::new();
    put(&e.docs, "a.docx", docx(&[("T", &["needle"])]));
    put(&e.docs, "b.csv", "a\nneedle\n");
    let mut s = e.store();
    s.add_folder(&e.docs, Some("docs"), &["DOCX".into()])
        .unwrap();
    s.update(&opts(), None, None).unwrap();
    assert_eq!(e.names("needle"), ["a.docx"]);
    assert!(s.add_folder(&e.docs, None, &["nope".into()]).is_err());
}

#[test]
fn bad_files_go_to_the_skipped_list_and_do_not_stop_the_run() {
    let e = Env::new();
    put(&e.docs, "good.docx", docx(&[("T", &["findable"])]));
    put(&e.docs, "corrupt.docx", b"this is not a zip file at all");
    put(
        &e.docs,
        "truncated.xlsx",
        &xlsx(&[("S", false, &[&["x"]])])[..40],
    );
    put(&e.docs, "locked.docx", encrypted());
    put(
        &e.docs,
        "old.doc",
        b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1 legacy",
    );
    put(&e.docs, "huge.csv", "a\n".repeat(100_000));
    let mut s = e.store();
    s.add_folder(&e.docs, Some("docs"), &[]).unwrap();
    let r = s
        .update(
            &UpdateOptions {
                max_file_bytes: 100_000,
                ..opts()
            },
            None,
            None,
        )
        .unwrap();
    // The 200 KB csv is over the 100 KB cap; the docx files are small enough to be read.
    assert_eq!(r.skipped, 5, "{r:?}");
    assert_eq!(e.names("findable"), ["good.docx"]);
    let mut by_name: Vec<(String, SkipReason)> = s
        .skipped()
        .into_iter()
        .map(|f| {
            (
                Path::new(&f.path)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                f.reason,
            )
        })
        .collect();
    by_name.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        by_name,
        [
            ("corrupt.docx".to_string(), SkipReason::Damaged),
            ("huge.csv".to_string(), SkipReason::TooLarge),
            ("locked.docx".to_string(), SkipReason::PasswordProtected),
            ("old.doc".to_string(), SkipReason::Unsupported),
            ("truncated.xlsx".to_string(), SkipReason::Damaged),
        ]
    );
    let st = s.status();
    assert_eq!((st.files_indexed, st.files_skipped), (1, 5));
    // Skipped files are not retried until they change.
    let capped = UpdateOptions {
        max_file_bytes: 100_000,
        ..opts()
    };
    let r = s.update(&capped, None, None).unwrap();
    assert_eq!((r.skipped, r.unchanged), (0, 6));
}

#[test]
fn a_skipped_file_is_indexed_once_it_is_fixed() {
    let e = Env::new();
    let p = put(&e.docs, "later.docx", b"junk");
    let mut s = e.indexed();
    assert_eq!(s.skipped().len(), 1);
    std::fs::write(&p, docx(&[("T", &["repaired text"])])).unwrap();
    touch_later(&p, 5);
    s.update(&opts(), None, None).unwrap();
    assert!(s.skipped().is_empty());
    assert_eq!(e.names("repaired"), ["later.docx"]);
}

#[test]
fn a_file_that_becomes_unreadable_leaves_the_results() {
    let e = Env::new();
    let p = put(&e.docs, "a.docx", docx(&[("T", &["findme"])]));
    let mut s = e.indexed();
    std::fs::write(&p, b"now damaged").unwrap();
    touch_later(&p, 5);
    s.update(&opts(), None, None).unwrap();
    assert!(e.find("findme").files.is_empty());
    assert_eq!(s.skipped().len(), 1);
}

#[test]
fn forget_and_remove_and_rebuild() {
    let e = Env::new();
    let other = e.root.join("other");
    put(&e.docs, "a.csv", "x\nalpha\n");
    put(&other, "b.csv", "x\nbeta\n");
    let mut s = e.indexed();
    s.add_folder(&other, Some("other"), &[]).unwrap();
    s.update(&opts(), None, None).unwrap();
    assert_eq!(s.status().files_indexed, 2);

    // Forget one folder: its entries go, its settings stay.
    assert_eq!(s.forget(Some("other")).unwrap(), 1);
    assert!(e.find("beta").files.is_empty());
    assert_eq!(e.names("alpha"), ["a.csv"]);
    assert_eq!(s.status().folders.len(), 2);
    s.update(&opts(), None, None).unwrap();
    assert_eq!(e.names("beta"), ["b.csv"], "an update brings it back");

    // Remove drops the folder from the settings too.
    s.remove_folder("other").unwrap();
    assert!(e.find("beta").files.is_empty());
    assert_eq!(s.status().folders.len(), 1);
    assert!(s.remove_folder("other").is_err());
    s.update(&opts(), None, None).unwrap();
    assert!(e.find("beta").files.is_empty());

    // Forget everything.
    s.forget(None).unwrap();
    assert!(e.find("alpha").files.is_empty());
    assert_eq!(s.status().files_indexed, 0);

    // Rebuild reads everything again.
    drop(s);
    let (s, r) = IndexStore::rebuild(&e.index, &opts(), None).unwrap();
    assert_eq!(r.added, 1);
    assert_eq!(s.status().files_indexed, 1);
    assert_eq!(e.names("alpha"), ["a.csv"]);
}

#[test]
fn a_folder_that_is_not_there_keeps_its_files() {
    let e = Env::new();
    put(&e.docs, "a.csv", "x\nalpha\n");
    let mut s = e.indexed();
    let moved = e.root.join("moved");
    std::fs::rename(&e.docs, &moved).unwrap();
    let r = s.update(&opts(), None, None).unwrap();
    assert_eq!(r.missing_folders, ["docs"]);
    assert_eq!(r.removed, 0);
    assert_eq!(e.names("alpha"), ["a.csv"]);
}

#[test]
fn settings_edited_by_hand_are_honoured() {
    let e = Env::new();
    put(&e.docs, "a.csv", "x\nalpha\n");
    drop(e.store());
    let toml = format!(
        "exclude = []\n\n[[folder]]\nname = \"hand\"\npath = {:?}\ntypes = [\"csv\"]\n",
        e.docs.display().to_string()
    );
    std::fs::write(e.index.join("fetlar-index.toml"), toml).unwrap();
    let mut s = IndexStore::open(&e.index, OpenMode::Existing).unwrap();
    s.update(&opts(), None, None).unwrap();
    assert_eq!(e.names("alpha"), ["a.csv"]);
    assert_eq!(s.status().folders[0].name, "hand");
}

#[test]
fn search_without_an_index_says_so() {
    let e = Env::new();
    let r = search(&e.root.join("nothing"), "x", &SearchOptions::default());
    assert!(matches!(r, Err(Error::NoIndex(_))));
    assert!(matches!(
        IndexStore::open(&e.root.join("nothing"), OpenMode::Existing),
        Err(Error::NoIndex(_))
    ));
    let e2 = Env::new();
    e2.store();
    assert!(matches!(
        search(&e2.index, "  ، ", &SearchOptions::default()),
        Err(Error::Usage(_))
    ));
}

#[test]
fn json_shape_of_results() {
    let e = Env::new();
    put(
        &e.docs,
        "a.docx",
        docx(&[("Heading", &["some words here"])]),
    );
    e.indexed();
    let v = serde_json::to_value(e.find("words")).unwrap();
    assert_eq!(v["query"], "words");
    let f = &v["files"][0];
    for k in [
        "path",
        "kind",
        "folder",
        "modified_ms",
        "size",
        "score",
        "hits",
    ] {
        assert!(f.get(k).is_some(), "missing {k}");
    }
    let h = &f["hits"][0];
    assert_eq!(h["location"], "Heading");
    assert!(h["snippet"].as_str().unwrap().contains("words"));
    assert_eq!(h["highlights"][0].as_array().unwrap().len(), 2);
    let status = serde_json::to_value(e.store().status()).unwrap();
    for k in [
        "index_dir",
        "folders",
        "files_indexed",
        "files_skipped",
        "last_update",
        "size_bytes",
    ] {
        assert!(status.get(k).is_some(), "missing {k}");
    }
}

#[cfg(unix)]
#[test]
fn the_index_folder_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let e = Env::new();
    put(&e.docs, "a.csv", "x\nalpha\n");
    e.indexed();
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&e.index), 0o700);
    assert_eq!(mode(&e.index.join("fetlar-tantivy")), 0o700);
    // A folder made by an older version with open permissions is tightened.
    std::fs::set_permissions(&e.index, std::fs::Permissions::from_mode(0o755)).unwrap();
    e.store();
    assert_eq!(mode(&e.index), 0o700);
}

#[cfg(unix)]
#[test]
fn nested_missing_parents_are_private_too() {
    use std::os::unix::fs::PermissionsExt;
    let e = Env::new();
    let deep = e.root.join("a").join("b").join("idx");
    IndexStore::open(&deep, OpenMode::Create).unwrap();
    for p in [deep.clone(), deep.parent().unwrap().to_path_buf()] {
        assert_eq!(
            std::fs::metadata(p).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
}

#[test]
fn many_files_in_parallel_all_land() {
    let e = Env::new();
    for i in 0..60 {
        put(
            &e.docs,
            &format!("sub{}/f{i}.csv", i % 4),
            format!("id,word\n{i},token{i}\n"),
        );
    }
    let s = e.indexed();
    assert_eq!(s.status().files_indexed, 60);
    for i in [0, 17, 59] {
        assert_eq!(e.names(&format!("token{i}")), [format!("f{i}.csv")]);
    }
}

#[test]
fn a_folder_that_is_not_an_index_is_refused_and_left_alone() {
    let e = Env::new();
    // Someone's documents, with a `data` folder and a file that looks like ours.
    let mine = e.root.join("thesis");
    put(&mine, "data/thesis.txt", "years of work");
    put(&mine, "catalog.json", "{}");
    put(&mine, "notes.docx", "x");
    for mode in [OpenMode::Create, OpenMode::Fresh, OpenMode::Existing] {
        assert!(IndexStore::open(&mine, mode).is_err());
    }
    assert!(IndexStore::rebuild(&mine, &opts(), None).is_err());
    assert!(search(&mine, "work", &SearchOptions::default()).is_err());
    assert_eq!(
        std::fs::read_to_string(mine.join("data/thesis.txt")).unwrap(),
        "years of work"
    );
    assert!(mine.join("notes.docx").is_file() && mine.join("catalog.json").is_file());
    assert!(!mine.join(".fetlar-index").exists());
    let err = IndexStore::open(&mine, OpenMode::Create).err().unwrap();
    assert!(matches!(err, Error::Usage(_)), "{err}");
}

#[cfg(unix)]
#[test]
fn a_home_like_folder_is_never_chmoded() {
    use std::os::unix::fs::PermissionsExt;
    let e = Env::new();
    let home = e.root.join("home");
    put(&home, "Documents/a.txt", "a");
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(IndexStore::open(&home, OpenMode::Create).is_err());
    assert_eq!(
        std::fs::metadata(&home).unwrap().permissions().mode() & 0o777,
        0o755
    );
}

#[test]
fn an_empty_folder_becomes_an_index_and_is_then_recognised() {
    let e = Env::new();
    std::fs::create_dir_all(&e.index).unwrap();
    e.store();
    assert!(e.index.join(".fetlar-index").is_file());
    assert!(fetlar_index::is_ours(&e.index));
    // Opened again, and rebuilt, it is still an index and only its own parts are replaced.
    put(&e.index, "someone-elses.txt", "kept");
    let (_s, _) = IndexStore::rebuild(&e.index, &opts(), None).unwrap();
    assert!(e.index.join("someone-elses.txt").is_file());
}

#[test]
fn stemming_does_not_join_different_words() {
    let e = Env::new();
    // One file per word, so a hit names the word that matched.
    for (name, word) in [
        ("lubnan", "لبنان"),
        ("tameen", "تأمين"),
        ("ilham", "إلهام"),
        ("sudan", "السودان"),
        ("tamreen", "تمرين"),
        ("insan", "إنسان"),
        ("alwan", "ألوان"),
        ("kitab", "كتاب"),
        ("wazir", "وزير"),
        ("mudda", "مدة"),
        ("wmudda", "ومدة"),
    ] {
        put(&e.docs, &format!("{name}.csv"), format!("x\n{word}\n"));
    }
    e.indexed();
    for (query, wrong) in [
        ("لبن", "lubnan"),
        ("تام", "tameen"),
        ("هام", "ilham"),
        ("سود", "sudan"),
        ("تمر", "tamreen"),
        ("انس", "insan"),
        ("وان", "alwan"),
        ("تاب", "kitab"),
        ("زير", "wazir"),
    ] {
        let names = e.names(query);
        assert!(
            !names.contains(&format!("{wrong}.csv")),
            "{query} must not find {wrong}: {names:?}"
        );
    }
    // The word itself, with or without the article and spelling variants, is found.
    assert!(e.names("لبنان").contains(&"lubnan.csv".to_string()));
    assert!(e.names("إلهام").contains(&"ilham.csv".to_string()));
    assert!(e.names("الهام").contains(&"ilham.csv".to_string()));
    assert!(e.names("السودان").contains(&"sudan.csv".to_string()));
    assert!(e.names("تامين").contains(&"tameen.csv".to_string()));
    // The exact spelling ranks first.
    assert_eq!(e.names("مدة")[0], "mudda.csv");
    // With the و the two files score alike (the query is also tried without it), so the path decides.
    assert_eq!(e.names("ومدة"), ["mudda.csv", "wmudda.csv"]);
    // A leading و in the query is also tried without it, and only the query is cut.
    assert!(e.names("ومدة").contains(&"mudda.csv".to_string()));
    assert!(e.names("وكتاب").contains(&"kitab.csv".to_string()));
    assert!(!e.names("زير").contains(&"wazir.csv".to_string()));
}

#[test]
fn composed_and_decomposed_text_match_and_numbers_stay_whole() {
    let e = Env::new();
    put(
        &e.docs,
        "n.csv",
        "k,v\ncafe\u{0301} total,12.500\nprice,\"1,200\"\ndue,٣٠٫٥\ndate,2026-11-27\n",
    );
    e.indexed();
    assert_eq!(e.names("caf\u{00e9}"), ["n.csv"]);
    for q in ["12.500", "1200", "1,200", "30.5", "٣٠٫٥", "2026-11-27"] {
        assert_eq!(e.names(q), ["n.csv"], "{q}");
    }
    let r = e.find("12.500");
    let h = &r.files[0].hits[0];
    assert_eq!(&h.snippet[h.highlights[0][0]..h.highlights[0][1]], "12.500");
    let r = e.find("1200");
    let h = &r.files[0].hits[0];
    assert_eq!(&h.snippet[h.highlights[0][0]..h.highlights[0][1]], "1,200");
    assert!(e.find("12").files.is_empty());
}

#[test]
fn overlong_queries_are_refused() {
    let e = Env::new();
    put(&e.docs, "a.csv", "x\nword\n");
    e.indexed();
    let long = "word ".repeat(70);
    assert!(matches!(
        search(&e.index, &long, &SearchOptions::default()),
        Err(Error::Usage(_))
    ));
    let big = "a".repeat(2000);
    assert!(search(&e.index, &big, &SearchOptions::default()).is_err());
}

#[test]
fn raised_limits_retry_skipped_files() {
    let e = Env::new();
    put(
        &e.docs,
        "big.csv",
        format!("x\n{}\n", "needle ".repeat(300_000)),
    );
    let mut s = e.store();
    s.add_folder(&e.docs, Some("docs"), &[]).unwrap();
    let small = UpdateOptions {
        max_file_bytes: 1 << 20,
        ..opts()
    };
    s.update(&small, None, None).unwrap();
    assert_eq!(s.skipped()[0].reason, SkipReason::TooLarge);
    // Same limit: not tried again. A larger one: indexed.
    let r = s.update(&small, None, None).unwrap();
    assert_eq!((r.unchanged, r.added), (1, 0));
    let r = s.update(&opts(), None, None).unwrap();
    assert_eq!(r.added + r.updated, 1);
    assert!(s.skipped().is_empty());
    assert_eq!(e.names("needle"), ["big.csv"]);
}

#[test]
fn a_longer_timeout_retries_timed_out_files() {
    let e = Env::new();
    put(&e.docs, "a.csv", "x\nneedle\n");
    let mut s = e.indexed();
    let key = s.catalog.files.keys().next().unwrap().clone();
    let entry = s.catalog.files.get_mut(&key).unwrap();
    entry.skipped = Some(fetlar_index::catalog::Skip {
        reason: SkipReason::TimedOut,
        detail: "slow".into(),
    });
    entry.timeout_secs = 1;
    // Same limit: left alone. A longer one: read again.
    let same = UpdateOptions {
        timeout: std::time::Duration::from_secs(1),
        ..opts()
    };
    assert_eq!(s.update(&same, None, None).unwrap().unchanged, 1);
    let r = s.update(&opts(), None, None).unwrap();
    assert_eq!(r.updated, 1);
    assert!(s.skipped().is_empty());
}

#[test]
fn changing_hidden_reindexes_the_files_it_affects() {
    let e = Env::new();
    put(
        &e.docs,
        "b.xlsx",
        xlsx(&[("Open", false, &[&["a"]]), ("Secret", true, &[&["needle"]])]),
    );
    let mut s = e.indexed();
    assert!(e.find("needle").files.is_empty());
    let hidden = UpdateOptions {
        hidden: true,
        ..opts()
    };
    let r = s.update(&hidden, None, None).unwrap();
    assert_eq!(r.updated, 1);
    assert_eq!(e.names("needle"), ["b.xlsx"]);
    // Running with the same setting again reads nothing; going back drops it again.
    assert_eq!(s.update(&hidden, None, None).unwrap().unchanged, 1);
    s.update(&opts(), None, None).unwrap();
    assert!(e.find("needle").files.is_empty());
}

#[test]
fn an_interrupted_update_leaves_no_duplicates() {
    let e = Env::new();
    put(&e.docs, "a.csv", "x\nneedle\n");
    let mut s = e.indexed();
    let catalog = e.index.join("catalog.json");
    let before = std::fs::read(&catalog).unwrap();
    put(&e.docs, "b.csv", "x\nneedle too\n");
    s.update(&opts(), None, None).unwrap();
    drop(s);
    // As if the process died after the index was committed but before the catalog was saved.
    std::fs::write(&catalog, before).unwrap();
    let mut s = IndexStore::open(&e.index, OpenMode::Existing).unwrap();
    assert_eq!(s.catalog.files.len(), 1);
    let r = s.update(&opts(), None, None).unwrap();
    assert_eq!(r.added, 1);
    let found = search(
        &e.index,
        "needle",
        &SearchOptions {
            per_file: 10,
            ..SearchOptions::default()
        },
    )
    .unwrap();
    assert_eq!(found.files.len(), 2);
    for f in &found.files {
        assert_eq!(f.hits.len(), 1, "{} appears once", f.path);
    }
    // An edit of a file the catalog did not know about is also clean.
    let a = e.docs.join("a.csv");
    std::fs::write(&a, "x\nneedle changed\n").unwrap();
    touch_later(&a, 5);
    s.update(&opts(), None, None).unwrap();
    let found = search(&e.index, "changed", &SearchOptions::default()).unwrap();
    assert_eq!(found.files[0].hits.len(), 1);
}

#[test]
fn a_touched_file_shows_its_new_time_in_results() {
    let e = Env::new();
    let a = put(&e.docs, "a.csv", "x\nneedle\n");
    let mut s = e.indexed();
    let old = e.find("needle").files[0].modified_ms;
    touch_later(&a, 3600);
    let r = s.update(&opts(), None, None).unwrap();
    assert_eq!((r.updated, r.unchanged), (0, 1));
    let new = e.find("needle").files[0].modified_ms;
    assert!(new >= old + 3_000_000, "{old} -> {new}");
    assert_eq!(e.find("needle").files[0].hits.len(), 1);
}

#[test]
fn excludes_match_names_and_paths_inside_the_folder_only() {
    let e = Env::new();
    // The parents of the folder contain "secret", which must not matter.
    let docs = e.root.join("my-secret-stuff").join("docs");
    put(&docs, "keep.csv", "x\nneedle\n");
    put(&docs, "secret-projects/hide.csv", "x\nneedle\n");
    put(&docs, "a/b/deep.csv", "x\nneedle\n");
    put(&docs, "a/shallow.csv", "x\nneedle\n");
    let mut s = e.store();
    s.add_folder(&docs, Some("d"), &[]).unwrap();
    s.settings.exclude.push("*secret*".into());
    s.settings.exclude.push("a/*.csv".into());
    s.save_settings().unwrap();
    s.update(&opts(), None, None).unwrap();
    let mut got = e.names("needle");
    got.sort();
    // `*` does not cross `/`: a/*.csv leaves a/b/deep.csv.
    assert_eq!(got, ["deep.csv", "keep.csv"]);
}

#[test]
fn many_large_files_wait_for_memory_but_all_get_read() {
    let e = Env::new();
    for i in 0..6 {
        put(
            &e.docs,
            &format!("f{i}.csv"),
            format!("x\ntoken{i} {}\n", "pad ".repeat(5000)),
        );
    }
    let mut s = e.store();
    s.add_folder(&e.docs, Some("docs"), &[]).unwrap();
    // A budget smaller than one file still lets files through, one at a time.
    s.update(
        &UpdateOptions {
            max_inflight_bytes: 1000,
            threads: 4,
            ..opts()
        },
        None,
        None,
    )
    .unwrap();
    assert_eq!(s.status().files_indexed, 6);
    assert_eq!(e.names("token5"), ["f5.csv"]);
}

mod watching {
    use super::*;
    use fetlar_index::{WatchEvent, WatchOptions, Watcher};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn start(env: &Env) -> (Watcher, mpsc::Receiver<WatchEvent>) {
        let (tx, rx) = mpsc::channel();
        let w = Watcher::start(
            &env.index,
            WatchOptions {
                debounce: Duration::from_millis(300),
                max_wait: Duration::from_secs(5),
                update: opts(),
            },
            move |e| {
                let _ = tx.send(e);
            },
        )
        .unwrap();
        // Wait until it is listening.
        loop {
            match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
                WatchEvent::Watching(_) => break,
                _ => continue,
            }
        }
        (w, rx)
    }

    /// Wait until `cond` holds, polling the search.
    fn until(what: &str, mut cond: impl FnMut() -> bool) {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(20) {
            if cond() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("timed out waiting for {what}");
    }

    #[test]
    fn follows_create_modify_rename_and_delete() {
        let env = Env::new();
        let _store = env.indexed();
        drop(_store);
        let (w, _rx) = start(&env);

        let p = put(
            &env.docs,
            "new.docx",
            docx(&[("Intro", &["zebrafinch alpha"])]),
        );
        until("create", || env.names("zebrafinch") == ["new.docx"]);

        std::fs::write(&p, docx(&[("Intro", &["quokka beta"])])).unwrap();
        touch_later(&p, 5);
        until("modify", || {
            env.names("quokka") == ["new.docx"] && env.names("zebrafinch").is_empty()
        });

        let moved = env.docs.join("renamed.docx");
        std::fs::rename(&p, &moved).unwrap();
        until("rename", || env.names("quokka") == ["renamed.docx"]);

        std::fs::remove_file(&moved).unwrap();
        until("delete", || env.names("quokka").is_empty());
        w.stop();
    }

    #[test]
    fn a_burst_is_one_update_and_excluded_files_are_ignored() {
        let env = Env::new();
        let _store = env.indexed();
        drop(_store);
        let (w, rx) = start(&env);

        put(&env.docs, "~$lock.docx", b"x");
        put(&env.docs, "notes.txt", b"x");
        for i in 0..8 {
            put(
                &env.docs,
                &format!("f{i}.docx"),
                docx(&[("A", &["lemurword"])]),
            );
        }
        until("burst", || env.names("lemurword").len() == 8);
        w.stop();
        let mut updates = 0;
        while let Ok(e) = rx.recv_timeout(Duration::from_millis(200)) {
            if matches!(e, WatchEvent::Updated { .. }) {
                updates += 1;
            }
        }
        assert!((1..=3).contains(&updates), "updates: {updates}");
    }

    #[test]
    fn search_works_while_an_update_runs_and_refresh_picks_up_new_folders() {
        let env = Env::new();
        let mut store = env.indexed();
        let (w, _rx) = start(&env);
        let extra = env.root.join("extra");
        std::fs::create_dir_all(&extra).unwrap();
        put(&extra, "e.docx", docx(&[("A", &["gazelleword"])]));
        store.add_folder(&extra, Some("extra"), &[]).unwrap();
        drop(store);
        w.refresh();
        w.update_now();
        until("new folder", || env.names("gazelleword") == ["e.docx"]);
        put(&extra, "g.docx", docx(&[("A", &["ibexword"])]));
        until("watching the new folder", || {
            env.names("ibexword") == ["g.docx"]
        });
        drop(w);
    }
}

#[cfg(unix)]
mod index_inside_a_watched_folder {
    use super::*;
    use fetlar_index::{WatchEvent, WatchOptions, Watcher};
    use std::sync::mpsc;
    use std::time::Duration;

    /// The index lives inside a watched folder that the watcher reaches through a symlinked spelling: its own
    /// writes must never trigger another update.
    #[test]
    fn its_own_writes_do_not_loop() {
        let env = Env::new();
        let docs = env.root.join("real").join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        put(&docs, "a.docx", docx(&[("A", &["quokka"])]));
        let link = env.root.join("link");
        std::os::unix::fs::symlink(env.root.join("real"), &link).unwrap();
        // The index is inside the folder it indexes, named through the link.
        let index = link.join("docs").join("idx");
        let mut store = IndexStore::open(&index, OpenMode::Create).unwrap();
        store
            .add_folder(&link.join("docs"), Some("docs"), &[])
            .unwrap();
        store.update(&opts(), None, None).unwrap();
        drop(store);

        let (tx, rx) = mpsc::channel();
        let w = Watcher::start(
            &index,
            WatchOptions {
                debounce: Duration::from_millis(200),
                max_wait: Duration::from_secs(2),
                update: opts(),
            },
            move |e| {
                let _ = tx.send(e);
            },
        )
        .unwrap();
        w.update_now();
        std::thread::sleep(Duration::from_millis(3500));
        w.stop();
        let updates = rx
            .try_iter()
            .filter(|e| matches!(e, WatchEvent::Updating(_)))
            .count();
        assert!(
            updates <= 1,
            "the index re-triggered itself: {updates} updates"
        );
    }
}

#[test]
fn spreadsheet_hits_say_which_cell_matched() {
    let e = Env::new();
    put(
        &e.docs,
        "budget.xlsx",
        xlsx(&[
            (
                "Budget",
                false,
                &[
                    &["Item", "Amount", "Note"],
                    &["Rent", "1200", "paid"],
                    &["Travel", "300", "invoice pending"],
                    &["Phone", "80", "invoice pending"],
                ],
            ),
            (
                "My Sheet",
                false,
                &[&["alpha", "beta"], &["", "gamma pending"]],
            ),
        ]),
    );
    put(
        &e.docs,
        "notes.docx",
        docx(&[("Intro", &["invoice pending here"])]),
    );
    let _s = e.indexed();
    let r = e.find("invoice");
    let sheet = r
        .files
        .iter()
        .find(|f| f.path.ends_with("budget.xlsx"))
        .unwrap();
    let cell = sheet.hits[0].cell.as_ref().unwrap();
    assert_eq!(cell.reference, "Budget!C3");
    assert_eq!(
        (cell.sheet.as_str(), cell.address.as_str()),
        ("Budget", "C3")
    );
    assert_eq!(cell.more, 1, "C4 matches too");
    // A Word hit has no cell.
    let doc = r
        .files
        .iter()
        .find(|f| f.path.ends_with("notes.docx"))
        .unwrap();
    assert!(doc.hits.iter().all(|h| h.cell.is_none()));
    // A sheet name with a space is quoted; a blank cell before the match does not shift the column.
    let r = e.find("gamma");
    let cell = r.files[0].hits[0].cell.as_ref().unwrap();
    assert_eq!(cell.reference, "'My Sheet'!B2");
    assert_eq!(cell.more, 0);
}

#[test]
fn an_index_of_another_format_is_rebuilt_when_updated_and_refused_when_searched() {
    let e = Env::new();
    put(&e.docs, "a.docx", docx(&[("One", &["needle"])]));
    drop(e.indexed());
    // Pretend the index was made by an older version.
    let marker = e.index.join(fetlar_index::MARKER_FILE);
    std::fs::write(&marker, "fetlar-index 2\n").unwrap();
    let cat = e.index.join("catalog.json");
    let text = std::fs::read_to_string(&cat).unwrap();
    std::fs::write(&cat, text.replacen("\"version\":3", "\"version\":2", 1)).unwrap();
    let err = search(&e.index, "needle", &SearchOptions::default()).unwrap_err();
    assert!(err.to_string().contains("rebuild"), "{err}");
    assert!(fetlar_index::needs_rebuild(&e.index));
    let mut s = e.store();
    assert!(!fetlar_index::needs_rebuild(&e.index));
    s.update(&opts(), None, None).unwrap();
    assert_eq!(e.names("needle"), ["a.docx"]);
    let marker = std::fs::read_to_string(&marker).unwrap();
    assert_eq!(
        marker.trim(),
        format!("fetlar-index {}", fetlar_index::FORMAT_VERSION)
    );
}

#[test]
fn a_folder_that_is_not_an_index_is_never_emptied_by_a_format_change() {
    let e = Env::new();
    let keep = put(&e.docs, "keep.txt", "mine");
    // No marker: this is somebody's folder, so it is refused and left alone.
    assert!(IndexStore::open(&e.docs, OpenMode::Create).is_err());
    assert!(keep.exists());
}

#[test]
fn an_index_made_by_a_newer_fetlar_is_refused_and_left_alone() {
    let e = Env::new();
    put(&e.docs, "a.docx", docx(&[("One", &["needle"])]));
    drop(e.indexed());
    let marker = e.index.join(fetlar_index::MARKER_FILE);
    std::fs::write(&marker, "fetlar-index 99\n").unwrap();
    let cat = e.index.join("catalog.json");
    let text = std::fs::read_to_string(&cat).unwrap();
    let newer = text.replacen("\"version\":3", "\"version\":99", 1);
    std::fs::write(&cat, &newer).unwrap();
    assert!(fetlar_index::made_by_newer(&e.index));
    assert!(!fetlar_index::needs_rebuild(&e.index));
    for mode in [OpenMode::Create, OpenMode::Existing, OpenMode::Fresh] {
        let err = IndexStore::open(&e.index, mode).err().unwrap();
        assert!(err.to_string().contains("newer Fetlar"), "{err}");
    }
    let err = search(&e.index, "needle", &SearchOptions::default()).unwrap_err();
    assert!(err.to_string().contains("newer Fetlar"), "{err}");
    let err = IndexStore::rebuild(&e.index, &opts(), None).err().unwrap();
    assert!(err.to_string().contains("newer Fetlar"), "{err}");
    // Nothing was wiped or rewritten.
    assert_eq!(
        std::fs::read_to_string(&marker).unwrap(),
        "fetlar-index 99\n"
    );
    assert_eq!(std::fs::read_to_string(&cat).unwrap(), newer);
}

#[test]
fn an_update_that_is_cut_short_keeps_what_it_did_and_the_next_one_goes_on() {
    let e = Env::new();
    for i in 0..4 {
        put(
            &e.docs,
            &format!("f{i}.docx"),
            docx(&[("One", &["needle"])]),
        );
    }
    let mut s = e.store();
    s.add_folder(&e.docs, Some("docs"), &[]).unwrap();
    // The time is already up: nothing is started, nothing is lost, and the count says what is left.
    let early = UpdateOptions {
        stop_at: Some(std::time::Instant::now()),
        ..opts()
    };
    let r = s.update(&early, None, None).unwrap();
    assert_eq!((r.added, r.deferred), (0, 4));
    // A later call (with time) reads them all; a cut-short one in between keeps what it read.
    let r = s.update(&opts(), None, None).unwrap();
    assert_eq!((r.added, r.deferred), (4, 0));
    assert_eq!(e.names("needle").len(), 4);
    put(&e.docs, "f9.docx", docx(&[("One", &["needle"])]));
    let r = s.update(&early, None, None).unwrap();
    assert_eq!((r.deferred, r.unchanged), (1, 4));
    assert_eq!(e.names("needle").len(), 4);
}

#[test]
fn equal_scores_are_ordered_by_path_and_place_every_time() {
    let e = Env::new();
    // Identical files score alike; they are added in an order that is not the sorted one.
    for name in ["m.docx", "b.docx", "z.docx", "a.docx", "k/c.docx"] {
        put(
            &e.docs,
            name,
            docx(&[
                ("One", &["shared phrase here"]),
                ("Two", &["shared phrase here"]),
                ("Three", &["shared phrase here"]),
            ]),
        );
    }
    let _s = e.indexed();
    let first = e.find("shared");
    let paths: Vec<String> = first.files.iter().map(|f| f.path.clone()).collect();
    assert_eq!(paths.len(), 5);
    let mut sorted = paths.clone();
    sorted.sort();
    assert_eq!(paths, sorted, "equal scores go by path");
    for f in &first.files {
        let ords: Vec<u64> = f.hits.iter().map(|h| h.ordinal).collect();
        let mut s = ords.clone();
        s.sort_unstable();
        assert_eq!(ords, s, "places read in document order");
        assert_eq!(f.hits[0].location, "One");
    }
    // A file's shown places are its earliest of equal score; the cut-off keeps the order too.
    let few = search(
        &e.index,
        "shared",
        &SearchOptions {
            limit: 3,
            per_file: 2,
            ..SearchOptions::default()
        },
    )
    .unwrap();
    assert_eq!(few.files.len(), 3);
    assert_eq!(
        few.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>(),
        sorted[..3]
    );
    assert!(few.files.iter().all(|f| f.hits.len() == 2));
    assert_eq!(few.files[0].hits[1].location, "Two");
    for _ in 0..5 {
        let again: Vec<String> = e
            .find("shared")
            .files
            .iter()
            .map(|f| f.path.clone())
            .collect();
        assert_eq!(again, paths);
    }
}

#[test]
fn identical_rows_each_get_their_own_cell() {
    let e = Env::new();
    put(
        &e.docs,
        "dup.xlsx",
        xlsx(&[(
            "Budget",
            false,
            &[
                &["Item", "Note"],
                &["Fee", "late"],
                &["", ""],
                &["Fee", "late"],
                &["Fee", "late"],
                &["Zed", "late"],
            ],
        )]),
    );
    let _s = e.indexed();
    // The rows are the same: the first one is the hit, and the others are counted, not mistaken for it.
    let r = e.find("fee");
    let cell = r.files[0].hits[0].cell.as_ref().unwrap();
    assert_eq!(cell.reference, "Budget!A2");
    assert_eq!(cell.more, 2);
    // A word only the row after the duplicates has is found at its own row, not at a duplicate's.
    let r = e.find("zed");
    let cell = r.files[0].hits[0].cell.as_ref().unwrap();
    assert_eq!(cell.reference, "Budget!A6");
    assert_eq!(cell.more, 0);
    // The same for a hidden duplicate above the visible one.
    let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
    w.add_sheet("Hid", SheetOptions::new()).unwrap();
    w.write_cells(["Item", "Note"].iter().map(|c| Cell::Text(c)))
        .unwrap();
    w.set_row(1, RowOptions::new().hidden()).unwrap();
    w.write_cells(["Twin", "dup"].iter().map(|c| Cell::Text(c)))
        .unwrap();
    w.write_cells(["Twin", "dup"].iter().map(|c| Cell::Text(c)))
        .unwrap();
    put(&e.docs, "hid.xlsx", w.finish().unwrap());
    let _s2 = e.indexed();
    let r = e.find("twin");
    let hid = r
        .files
        .iter()
        .find(|f| f.path.ends_with("hid.xlsx"))
        .unwrap();
    assert_eq!(hid.hits[0].cell.as_ref().unwrap().reference, "Hid!A3");
}

#[test]
fn an_old_xls_hit_says_which_cell_matched() {
    let e = Env::new();
    put(
        &e.docs,
        "budget.xls",
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/budget.xls")).unwrap(),
    );
    e.indexed();
    let r = e.find("zebrafish");
    let hit = &r.files[0].hits[0];
    assert_eq!(hit.location, "Sheet: Budget");
    let cell = hit.cell.as_ref().expect("an .xls hit has a cell");
    assert_eq!(cell.reference, "Budget!C14");
}

/// A workbook cut into locations a sheet at a time while it is read gives exactly the locations of the whole
/// read (text, then cells from the same pass or the long way): with addresses, past the cell limit (no
/// addresses at all), with a table title that has a line break, and with a hidden sheet (not read this way).
mod by_sheet {
    use super::*;
    use fetlar::{cells, Options};
    use fetlar_index::extract::{locations_with_cells, workbook_locations, Location};

    fn whole(data: Vec<u8>, o: &Options) -> Vec<Location> {
        let (doc, mut sheets) = cells::read_with_cells(data.clone(), None, o).unwrap();
        if sheets.is_none() {
            sheets = cells::read_cells(data, o).ok();
        }
        locations_with_cells(&doc, sheets.as_deref(), None)
    }

    fn streamed(data: Vec<u8>, o: &Options) -> Option<Vec<Location>> {
        workbook_locations(data, o, std::time::Duration::from_secs(3600)).unwrap()
    }

    fn off() -> Options {
        Options {
            parallel: false,
            ..Options::default()
        }
    }

    const ROWS: &[&[&str]] = &[
        &["Item", "Cost", "Note"],
        &["Laptops", "1200", "needle one"],
        &["", "", ""],
        &["Phones", "800", "needle\ntwo"],
    ];

    #[test]
    fn same_locations_as_the_whole_read() {
        let titled: &[&[&str]] = &[&["Line one\nline two"], &[""], &["A", "B"], &["1", "2"]];
        let data = xlsx(&[
            ("Data", false, ROWS),
            ("Titled", false, titled),
            ("Empty", false, &[]),
        ]);
        let a = streamed(data.clone(), &off()).expect("read a sheet at a time");
        assert_eq!(a, whole(data.clone(), &off()));
        assert!(a.iter().any(|l| l.cells.is_some()));
        // At the cell limit: the text stops there, and the sheets read keep their addresses.
        let mut small = off();
        small.limits.max_cells = 9;
        let a = streamed(data.clone(), &small).expect("read a sheet at a time");
        assert_eq!(a, whole(data, &small));
        // Over it once cells that only hold a formula count too: the long way refuses the workbook, so no
        // sheet has addresses, the first one included.
        let mut w = XlsxWriter::new(Vec::new(), XlsxOptions::default()).unwrap();
        w.add_sheet("Data", SheetOptions::new()).unwrap();
        for r in ROWS {
            w.write_cells(r.iter().map(|c| Cell::Text(c))).unwrap();
        }
        w.add_sheet("Sums", SheetOptions::new()).unwrap();
        for _ in 0..4 {
            let f = Cell::Formula {
                formula: "1+1",
                cached: fetlar::write::Cached::None,
            };
            w.write_cells([Cell::Text("x"), f]).unwrap();
        }
        let data = w.finish().unwrap();
        small.limits.max_cells = 11;
        let a = streamed(data.clone(), &small).expect("read a sheet at a time");
        assert_eq!(a, whole(data.clone(), &small));
        assert!(
            !a.is_empty() && a.iter().all(|l| l.cells.is_none()),
            "{a:#?}"
        );
        let a = streamed(data.clone(), &off()).expect("read a sheet at a time");
        assert_eq!(a, whole(data, &off()));
        assert!(a[0].cells.is_some(), "{a:#?}");
    }

    #[test]
    fn a_hidden_sheet_is_read_whole() {
        let data = xlsx(&[("Data", false, ROWS), ("Gone", true, ROWS)]);
        assert!(streamed(data.clone(), &off()).is_none());
        let all = Options {
            hidden: true,
            ..off()
        };
        assert_eq!(streamed(data.clone(), &all).unwrap(), whole(data, &all));
    }

    /// Every workbook in a folder (`FETLAR_BY_SHEET_DIR`), when it is set.
    #[test]
    fn folder_of_workbooks() {
        let Some(dir) = std::env::var_os("FETLAR_BY_SHEET_DIR") else {
            return;
        };
        let (mut checked, mut whole_read) = (0, 0);
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("xlsx") {
                continue;
            }
            let data = std::fs::read(&p).unwrap();
            let Ok(want) = std::panic::catch_unwind(|| whole(data.clone(), &off())) else {
                continue;
            };
            match streamed(data, &off()) {
                Some(got) => assert!(got == want, "{}", p.display()),
                None => whole_read += 1,
            }
            checked += 1;
        }
        eprintln!("{checked} workbooks compared, {whole_read} read whole");
    }
}
