//! Its own test binary: a stop request lasts for the rest of the process.
mod common;

use common::{write, Sandbox};
use maclean_core::cleaner::{CleanOptions, Cleaner};
use maclean_core::models::JunkCategory;
use maclean_core::scanner::JunkScanner;

/// Once a stop is asked for, a clean removes nothing more and records each
/// item it did not reach.
#[test]
fn a_stopped_clean_leaves_the_rest_and_says_so() {
    common::init();
    let box_home = Sandbox::new();
    write(&box_home.home, "Library/Caches/com.example.one/blob.bin", 100);
    write(&box_home.home, "Library/Caches/com.example.two/blob.bin", 100);
    let report = JunkScanner::new(box_home.home.clone(), false, i64::MAX)
        .scan(Some(&[JunkCategory::System].into_iter().collect()), 0);
    assert_eq!(report.items.len(), 2);

    assert!(!maclean_core::interrupt::request_stop());
    let result = Cleaner::new(box_home.home.clone(), false)
        .clean(&report.items, &CleanOptions { apply: true, permanent: true, ..CleanOptions::default() });

    assert!(result.deleted.is_empty());
    assert_eq!(result.skipped.len(), 2);
    assert!(result.skipped.iter().all(|item| item.reason == maclean_core::interrupt::NOT_REACHED));
    assert!(box_home.home.join("Library/Caches/com.example.one/blob.bin").exists());
}
