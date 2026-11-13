mod common;

use common::{write, Sandbox};
use maclean_core::json;
use maclean_core::rule_book::{CustomRule, CustomRuleMode, RuleBook, RuleFile, RuleOverride};
use maclean_core::rules;
use maclean_core::scanner::{JunkScanner, ScanEvent, ScanOptions, SkipReason};
use maclean_core::Risk;
use std::collections::HashMap;

#[test]
fn empty_book_matches_bundled_rules() {
    common::init();
    let box_home = Sandbox::new();
    let book = RuleBook::new(Some(box_home.home.join("rules.json")));

    let active: Vec<String> = book
        .active_rules()
        .into_iter()
        .map(|rule| rule.id)
        .collect();
    let bundled: Vec<String> = rules::bundled()
        .iter()
        .map(|rule| rule.id.clone())
        .collect();
    assert_eq!(active, bundled);
    assert!(book
        .resolved_rules()
        .iter()
        .all(|rule| rule.origin == rules::RuleOrigin::Bundled));
}

#[test]
fn disabling_removes_rule_from_active_set() {
    let box_home = Sandbox::new();
    let book = RuleBook::new(Some(box_home.home.join("rules.json")));

    book.set_enabled(false, "user-caches").unwrap();
    assert!(!book
        .active_rules()
        .iter()
        .any(|rule| rule.id == "user-caches"));
    assert!(book
        .resolved_rules()
        .iter()
        .any(|rule| rule.id == "user-caches"));

    book.set_enabled(true, "user-caches").unwrap();
    assert!(book
        .active_rules()
        .iter()
        .any(|rule| rule.id == "user-caches"));
    assert!(book.override_for("user-caches").is_none());
}

#[test]
fn override_applies_and_persists() {
    let box_home = Sandbox::new();
    let url = box_home.home.join("rules.json");
    let book = RuleBook::new(Some(url.clone()));

    book.set_override(
        Some(RuleOverride {
            title: Some("My caches".to_string()),
            risk: Some(Risk::Caution),
            autoselect: Some(false),
            excludes: Some(vec!["Keep*".to_string()]),
            ..RuleOverride::default()
        }),
        "user-caches",
    )
    .unwrap();

    let reopened = RuleBook::new(Some(url));
    let rule = reopened
        .resolved_rules()
        .into_iter()
        .find(|rule| rule.id == "user-caches")
        .unwrap();
    assert_eq!(rule.title, "My caches");
    assert_eq!(rule.risk, Risk::Caution);
    assert!(!rule.autoselect);
    assert_eq!(rule.excludes, vec!["Keep*".to_string()]);
    assert_eq!(rule.origin, rules::RuleOrigin::Edited);
    assert!(rule.is_excluded("KeepMe"));
}

#[test]
fn override_cannot_make_report_only_rule_autoselect() {
    let box_home = Sandbox::new();
    let book = RuleBook::new(Some(box_home.home.join("rules.json")));
    let report_only = rules::bundled()
        .iter()
        .find(|rule| rule.scan_only)
        .unwrap()
        .clone();

    book.set_override(
        Some(RuleOverride {
            autoselect: Some(true),
            ..RuleOverride::default()
        }),
        &report_only.id,
    )
    .unwrap();

    let rule = book
        .resolved_rules()
        .into_iter()
        .find(|rule| rule.id == report_only.id)
        .unwrap();
    assert_eq!(rule.autoselect, report_only.autoselect);
    assert!(rule.scan_only);
}

#[test]
fn custom_rule_validation() {
    let box_home = Sandbox::new();
    let home = box_home.home.clone();
    let check = |path: &str, mode: CustomRuleMode| -> bool {
        RuleBook::validate(
            &CustomRule {
                title: "t".to_string(),
                relative_path: path.to_string(),
                mode,
                ..CustomRule::default()
            },
            &home,
        )
        .is_ok()
    };

    assert!(check(
        "~/Library/Caches/com.example.app",
        CustomRuleMode::Contents
    ));
    assert!(check(
        "Library/Caches/com.example.app",
        CustomRuleMode::Whole
    ));
    assert!(check("~/.npm", CustomRuleMode::Contents));
    assert!(check("~/Downloads", CustomRuleMode::LargeFiles));
    assert!(!check("~", CustomRuleMode::Contents));
    assert!(!check("~/Documents", CustomRuleMode::Contents));
    assert!(!check("~/Library/Caches", CustomRuleMode::Contents));
    assert!(!check("~/Library/Keychains/x", CustomRuleMode::Contents));
    assert!(!check("~/Library/Mail/V10", CustomRuleMode::Contents));
    assert!(!check("~/.ssh", CustomRuleMode::Contents));
    assert!(!check("/etc/hosts", CustomRuleMode::Contents));
    assert!(!check("~/../other", CustomRuleMode::Contents));
    assert!(!check("~/Projects", CustomRuleMode::Contents));
    assert!(
        !check("~/Library/Caches/x", CustomRuleMode::Contents)
            || check("~/Library/Caches/x", CustomRuleMode::Whole)
    );
    assert!(RuleBook::validate(
        &CustomRule {
            title: " ".to_string(),
            relative_path: "~/Library/Caches/x".to_string(),
            ..CustomRule::default()
        },
        &home
    )
    .is_err());
}

#[test]
fn custom_rule_scans_through_engine() {
    common::init();
    let box_home = Sandbox::new();
    let book = RuleBook::new(Some(box_home.home.join("rules.json")));
    write(
        &box_home.home,
        "Library/Caches/com.example.tool/a.bin",
        4096,
    );
    write(
        &box_home.home,
        "Library/Caches/com.example.tool/keep.bin",
        4096,
    );

    let custom = CustomRule {
        title: "Example tool".to_string(),
        relative_path: "~/Library/Caches/com.example.tool".to_string(),
        mode: CustomRuleMode::Contents,
        excludes: vec!["keep*".to_string()],
        risk: Risk::Safe,
        autoselect: true,
        ..CustomRule::default()
    };
    book.upsert(&custom, &box_home.home).unwrap();
    let stored = book.custom_rules().first().unwrap().clone();
    assert_eq!(stored.relative_path, "Library/Caches/com.example.tool");

    let rule = book
        .active_rules()
        .into_iter()
        .find(|rule| rule.id == stored.id)
        .unwrap();
    assert_eq!(rule.origin, rules::RuleOrigin::Custom);
    assert!(!rule.requires_root);

    let scanner = JunkScanner::new(box_home.home.clone(), false, 500 * 1024 * 1024);
    let mut events: Vec<ScanEvent> = Vec::new();
    let report;
    {
        let mut observer = |event: &ScanEvent| events.push(event.clone());
        report = scanner.scan_with(ScanOptions {
            categories: None,
            min_bytes: 0,
            rules: Some(vec![rule]),
            observer: Some(&mut observer),
            is_cancelled: None,
        });
    }

    assert_eq!(report.items.len(), 1);
    assert!(report.items[0].path.ends_with("a.bin"));
    assert!(events
        .iter()
        .any(|event| matches!(event, ScanEvent::RuleStarted { .. })));
    assert!(events.iter().any(|event| matches!(
        event,
        ScanEvent::EntrySkipped {
            reason: SkipReason::Excluded,
            ..
        }
    )));
    assert!(events
        .iter()
        .any(|event| matches!(event, ScanEvent::ItemFound(_))));
    assert!(events.iter().any(|event| matches!(
        event,
        ScanEvent::RuleFinished {
            items: 1,
            examined: 2,
            ..
        }
    )));
}

#[test]
fn cancel_stops_scan() {
    common::init();
    let box_home = Sandbox::new();
    let scanner = JunkScanner::new(box_home.home.clone(), false, 500 * 1024 * 1024);
    let cancel = || true;
    let report = scanner.scan_with(ScanOptions {
        categories: None,
        min_bytes: 0,
        rules: Some(rules::bundled().to_vec()),
        observer: None,
        is_cancelled: Some(&cancel),
    });
    assert!(report.items.is_empty());
}

#[test]
fn import_rejects_unsafe_custom_rule() {
    let box_home = Sandbox::new();
    let book = RuleBook::new(Some(box_home.home.join("rules.json")));
    let file = RuleFile {
        version: 1,
        overrides: HashMap::new(),
        custom: vec![CustomRule {
            title: "bad".to_string(),
            relative_path: "~/Documents".to_string(),
            ..CustomRule::default()
        }],
    };
    let data = json::to_pretty(&file).unwrap();

    assert!(book.import_data(&data, &box_home.home).is_err());
    assert!(book.custom_rules().is_empty());
}

#[test]
fn delete_and_reset() {
    let box_home = Sandbox::new();
    let book = RuleBook::new(Some(box_home.home.join("rules.json")));

    book.upsert(
        &CustomRule {
            title: "x".to_string(),
            relative_path: "~/Library/Caches/x".to_string(),
            ..CustomRule::default()
        },
        &box_home.home,
    )
    .unwrap();
    book.set_enabled(false, "user-caches").unwrap();
    assert_eq!(book.custom_rules().len(), 1);

    book.delete_custom(&book.custom_rules()[0].id).unwrap();
    assert!(book.custom_rules().is_empty());

    book.reset_all().unwrap();
    assert_eq!(
        book.snapshot(),
        RuleFile {
            version: 1,
            overrides: HashMap::new(),
            custom: Vec::new(),
        }
    );
}
