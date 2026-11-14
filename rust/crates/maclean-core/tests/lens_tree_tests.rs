use maclean_core::lens_archive;
use maclean_core::lens_tree::{self, LensItem, LensKind, LensOptions, LensProgress};
use std::fs;
use std::path::Path;
use tempfile::TempDir;

fn make_root() -> TempDir {
    tempfile::tempdir().unwrap()
}

fn write(root: &Path, relative: &str, bytes: usize) {
    let url = root.join(relative);
    fs::create_dir_all(url.parent().unwrap()).unwrap();
    fs::write(url, vec![1u8; bytes]).unwrap();
}

fn tree_from(root: &TempDir) -> LensItem {
    lens_tree::scan(root.path(), &LensOptions::default(), &LensProgress::new()).root
}

#[test]
fn a_seed_only_changes_walk_order() {
    let root = make_root();
    write(root.path(), "small/a.txt", 10);
    write(root.path(), "big/movie.mov", 4_000_000);
    write(root.path(), "big/nested/deep.bin", 2_000_000);
    let options = LensOptions::default();
    let plain = lens_tree::scan(root.path(), &options, &LensProgress::new());
    let root_text = maclean_core::safety::standardized(&root.path().to_string_lossy());
    let seed = vec![
        format!("{}/big", root_text),
        format!("{}/small", root_text),
    ];
    let seeded = lens_tree::scan_seeded(root.path(), &options, &LensProgress::new(), &seed);
    assert_eq!(plain.root.node(5), seeded.root.node(5));
    assert_eq!(plain.root.bytes, seeded.root.bytes);
}

#[test]
fn totals_kinds_and_aggregation() {
    let root = make_root();
    write(root.path(), "a/movie.mov", 2_000_000);
    write(root.path(), "a/b/c/deep.pdf", 1_000_000);
    for index in 0..50 {
        write(root.path(), &format!("tiny/{}.txt", index), 100);
    }
    let tree = tree_from(&root);
    assert_eq!(tree.files, 52);
    assert_eq!(tree.folders, 4);
    assert!(tree.kind_bytes[LensKind::Video.raw_value()] >= 2_000_000);
    assert!(tree.kind_bytes[LensKind::Documents.raw_value()] >= 1_000_000);
    let tiny = tree.find(&format!("{}/tiny", tree.path)).unwrap();
    let aggregate = tiny
        .children
        .iter()
        .find(|child| child.is_aggregate)
        .unwrap();
    assert_eq!(aggregate.aggregate_count, 50 - LensOptions::default().keep_top_files);
    assert_eq!(tiny.children.iter().map(|child| child.files).sum::<i64>(), 50);
    assert_eq!(
        tree.lineage_len(&format!("{}/a/b/c/deep.pdf", tree.path)),
        Some(5)
    );
}

#[test]
fn hard_links_count_once() {
    let root = make_root();
    write(root.path(), "one/data.bin", 3_000_000);
    fs::create_dir_all(root.path().join("two")).unwrap();
    fs::hard_link(
        root.path().join("one/data.bin"),
        root.path().join("two/data.bin"),
    )
    .unwrap();
    let tree = tree_from(&root);
    assert!(tree.bytes < 4_000_000);
    assert_eq!(tree.files, 2);
}

#[test]
fn symlinks_are_not_followed() {
    let root = make_root();
    write(root.path(), "real/big.bin", 2_000_000);
    std::os::unix::fs::symlink(root.path(), root.path().join("loop")).unwrap();
    let tree = tree_from(&root);
    assert!(tree.bytes < 3_000_000);
}

#[test]
fn remove_updates_ancestors() {
    let root = make_root();
    write(root.path(), "x/y/big.bin", 2_000_000);
    write(root.path(), "x/keep.bin", 1_000_000);
    let mut tree = tree_from(&root);
    let before = tree.bytes;
    let target = format!("{}/x/y/big.bin", tree.path);
    let big = tree.find(&target).unwrap();
    let removed = big.bytes;
    assert!(tree.remove_path(&target).is_some());
    assert!(tree.find(&target).is_none());
    assert_eq!(tree.bytes, before - removed);
    assert_eq!(tree.files, 1);
    let x = tree.find(&format!("{}/x", tree.path)).unwrap();
    assert_eq!(x.bytes, tree.bytes);
}

#[test]
fn cancel_stops_early() {
    let root = make_root();
    for index in 0..20 {
        write(root.path(), &format!("d{}/f.bin", index), 1000);
    }
    let progress = LensProgress::new();
    progress.cancel();
    let result = lens_tree::scan(root.path(), &LensOptions::default(), &progress);
    assert!(result.cancelled);
    assert_eq!(result.root.files, 0);
}

#[test]
fn totals_and_tree_do_not_depend_on_the_walk_order() {
    let root = make_root();
    for index in 0..40 {
        write(
            root.path(),
            &format!("d{}/n{}/f{}.bin", index % 7, index % 3, index),
            100 + index * 13,
        );
    }
    write(root.path(), "d0/n0/large.mov", 4_000_000);
    let first = lens_tree::scan(root.path(), &LensOptions::default(), &LensProgress::new());
    for _ in 0..4 {
        let again = lens_tree::scan(root.path(), &LensOptions::default(), &LensProgress::new());
        assert_eq!(again.root.bytes, first.root.bytes);
        assert_eq!(again.root.files, first.root.files);
        assert_eq!(again.root.folders, first.root.folders);
        assert_eq!(again.root.kind_bytes, first.root.kind_bytes);
        assert_eq!(again.root.children.len(), first.root.children.len());
        for (left, right) in again.root.children.iter().zip(first.root.children.iter()) {
            assert_eq!(left.path, right.path);
            assert_eq!(left.bytes, right.bytes);
        }
    }
}

#[test]
fn files_at_or_above_the_threshold_are_kept_whatever_their_rank() {
    let root = make_root();
    // Fourteen files just over the keep threshold, so the top-file count alone
    // would drop two of them.
    for index in 0..14 {
        write(root.path(), &format!("c{}.bin", index), 1_048_576 + index);
    }
    let tree = tree_from(&root);
    assert_eq!(tree.children.iter().filter(|child| !child.is_aggregate).count(), 14);
    assert!(!tree.children.iter().any(|child| child.is_aggregate));
}

fn archive_tree() -> (TempDir, lens_tree::LensResult) {
    let root = make_root();
    for (path, size) in [
        ("a/movie.mov", 2_000_000usize),
        ("a/b/doc.pdf", 900_000),
        ("pkg.app/Contents/x", 50_000),
    ] {
        write(root.path(), path, size);
    }
    for index in 0..30 {
        write(root.path(), &format!("many/f{}.txt", index), 100 + index);
    }
    let result = lens_tree::scan(root.path(), &LensOptions::default(), &LensProgress::new());
    (root, result)
}

fn refresh_with(cached: &lens_tree::LensResult, root: &Path, paths: &[&str]) -> lens_tree::LensResult {
    let changes: Vec<maclean_core::lens_cache::Change> = paths
        .iter()
        .map(|path| maclean_core::lens_cache::Change {
            path: path.to_string(),
            deep: false,
        })
        .collect();
    let plan = lens_tree::RefreshPlan::from_changes(&cached.root.path, &changes);
    lens_tree::refresh(
        root,
        &LensOptions::default(),
        &LensProgress::new(),
        cached.clone(),
        &plan,
    )
}

#[test]
fn refresh_matches_a_fresh_scan_after_every_kind_of_mutation() {
    let root = make_root();
    write(root.path(), "a/big.bin", 2_000_000);
    write(root.path(), "a/b/small.txt", 5);
    write(root.path(), "a/b/c/deep.txt", 900_000);
    write(root.path(), "keep/x.txt", 400_000);
    let mut cached = lens_tree::scan(root.path(), &LensOptions::default(), &LensProgress::new());
    let root_text = cached.root.path.clone();

    type Mutation<'a> = (&'a str, Box<dyn Fn() + 'a>, Vec<String>);
    let steps: Vec<Mutation> = vec![
        (
            "create a file",
            Box::new(|| write(root.path(), "a/new.bin", 300_000)),
            vec![format!("{}/a/new.bin", root_text)],
        ),
        (
            "append in place",
            Box::new(|| {
                use std::io::Write;
                let mut file = fs::OpenOptions::new()
                    .append(true)
                    .open(root.path().join("a/big.bin"))
                    .unwrap();
                file.write_all(&[9u8; 500_000]).unwrap();
            }),
            vec![format!("{}/a/big.bin", root_text)],
        ),
        (
            "delete a file",
            Box::new(|| fs::remove_file(root.path().join("a/b/small.txt")).unwrap()),
            vec![format!("{}/a/b/small.txt", root_text)],
        ),
        (
            "rename a directory",
            Box::new(|| {
                fs::rename(root.path().join("keep"), root.path().join("renamed")).unwrap()
            }),
            vec![
                format!("{}/keep", root_text),
                format!("{}/renamed", root_text),
            ],
        ),
        (
            "move a directory in from outside",
            Box::new(|| {
                let outside = tempfile::tempdir().unwrap();
                write(outside.path(), "inner/data.bin", 1_500_000);
                fs::rename(outside.path().join("inner"), root.path().join("incoming")).unwrap();
            }),
            vec![format!("{}/incoming", root_text)],
        ),
        (
            "change a file deep in the tree",
            Box::new(|| write(root.path(), "a/b/c/deep.txt", 1_200_000)),
            vec![format!("{}/a/b/c/deep.txt", root_text)],
        ),
        (
            "replace a file by atomic rename",
            Box::new(|| {
                write(root.path(), "a/replacement.tmp", 2_500_000);
                fs::rename(
                    root.path().join("a/replacement.tmp"),
                    root.path().join("a/big.bin"),
                )
                .unwrap();
            }),
            vec![format!("{}/a/big.bin", root_text)],
        ),
    ];

    for (name, mutate, paths) in steps {
        mutate();
        let patched = refresh_with(&cached, root.path(), &paths.iter().map(|p| p.as_str()).collect::<Vec<_>>());
        let fresh = lens_tree::scan(root.path(), &LensOptions::default(), &LensProgress::new());
        maclean_core::lens_cache::same_result(&patched, &fresh)
            .unwrap_or_else(|reason| panic!("{}: {}", name, reason));
        cached = patched;
    }
}

#[test]
fn archive_round_trip_preserves_tree() {
    let (root, result) = archive_tree();
    let (data, _) = lens_archive::encode(&result, maclean_core::date::Date::now());
    let data = data.expect("encoded");
    let file = root.path().join("map.mlens");
    fs::write(&file, data).unwrap();
    let header = lens_archive::header_at(&file).expect("header");
    let loaded = lens_archive::read(&file).expect("read");
    let back = &loaded.root;
    assert_eq!(back.path, result.root.path);
    assert_eq!(back.bytes, result.root.bytes);
    assert_eq!(back.files, result.root.files);
    assert_eq!(back.folders, result.root.folders);
    assert_eq!(back.kind_bytes, result.root.kind_bytes);
    let doc = format!("{}/a/b/doc.pdf", result.root.path);
    assert_eq!(
        back.find(&doc).map(|item| item.bytes),
        result.root.find(&doc).map(|item| item.bytes)
    );
    let package = back.find(&format!("{}/pkg.app", result.root.path)).unwrap();
    assert!(package.is_package);
    let many = back.find(&format!("{}/many", back.path)).unwrap();
    assert!(many.children.iter().any(|child| child.is_aggregate));
    assert_eq!(
        lens_archive::header_at(&file).map(|value| value.items),
        Some(header.items)
    );
}

#[test]
fn folded_items_list_and_shrink() {
    let (root, result) = archive_tree();
    let mut tree = result.root;
    let many_path = format!("{}/many", tree.path);
    let aggregate_count = tree
        .find(&many_path)
        .unwrap()
        .children
        .iter()
        .find(|child| child.is_aggregate)
        .unwrap()
        .aggregate_count;
    let folded = {
        let many = tree.find(&many_path).unwrap();
        lens_tree::folded_items(many)
    };
    assert_eq!(folded.len(), aggregate_count);
    let victim = folded[0].clone();
    let before = (tree.bytes, tree.files);
    assert!(tree.remove_folded(&many_path, victim.bytes, 1, 0, Some(victim.kind)));
    assert_eq!(tree.bytes, before.0 - victim.bytes);
    assert_eq!(tree.files, before.1 - 1);
    let aggregate = tree
        .find(&many_path)
        .unwrap()
        .children
        .iter()
        .find(|child| child.is_aggregate)
        .unwrap();
    assert_eq!(aggregate.aggregate_count, aggregate_count - 1);
    drop(root);
}
