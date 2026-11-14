use maclean_core::corpus_scanner::CorpusScanner;
use maclean_core::macho;
use maclean_core::panther_corpus::PantherCorpus;
use maclean_core::protection_config::{ScanConfiguration, ScanOption};
use maclean_core::protection_scanner::Severity;
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Once;

struct Fixture {
    _directory: tempfile::TempDir,
    home: PathBuf,
    corpus: PathBuf,
}

impl Fixture {
    fn new() -> Fixture {
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().canonicalize().unwrap();
        let corpus = home.join("corpus.sqlite");
        Fixture {
            _directory: directory,
            home,
            corpus,
        }
    }

    fn exec(&self, sql: &str) {
        let connection = Connection::open(&self.corpus).unwrap();
        connection.execute_batch(sql).unwrap();
    }

    fn create(&self, payload: &[u8], malware_id: i64) {
        let library = self.home.join("Library");
        let evil_dir = self.home.join("Library/EvilDir");
        let launch_agent = self
            .home
            .join("Library/LaunchAgents/com.evil.agent.plist");
        let extension_id = "abcdefghijklmnopabcdefghijklmnop";
        let hash = sha256(payload);

        self.exec(&format!(
            "
            CREATE TABLE Metadata (Version TEXT PRIMARY KEY, IsDumpFull INTEGER, UpdateDate TEXT);
            CREATE TABLE Malware (ID INTEGER PRIMARY KEY, Name TEXT, Type TEXT, InfoLink TEXT);
            CREATE TABLE MalwareRuleHash (RuleID TEXT PRIMARY KEY, BaseVersion TEXT, MalwareID INTEGER, Size INTEGER, Hash TEXT);
            CREATE TABLE MalwareRulePath (RuleID TEXT PRIMARY KEY, BaseVersion TEXT, MalwareID INTEGER, Path TEXT, NameRegex TEXT, ContentsRegex TEXT);
            CREATE TABLE MalwareRuleLaunchAgent (RuleID TEXT PRIMARY KEY, BaseVersion TEXT, MalwareID INTEGER, Regex TEXT, Contents TEXT);
            CREATE TABLE MalwareRuleSafariExtension (RuleID TEXT PRIMARY KEY, BaseVersion TEXT, MalwareID INTEGER, Regex TEXT);
            CREATE TABLE MalwareRuleChromeExtension (RuleID TEXT PRIMARY KEY, BaseVersion TEXT, MalwareID INTEGER, ExtensionID TEXT, ContentsRegex TEXT);
            CREATE TABLE MalwareRuleHomepage (RuleID TEXT PRIMARY KEY, BaseVersion TEXT, MalwareID INTEGER, Regex TEXT);
            CREATE TABLE MalwareRuleProfile (RuleID TEXT PRIMARY KEY, BaseVersion TEXT, MalwareID INTEGER, IdentifierRegex TEXT);
            CREATE TABLE MalwareRuleTeamID (RuleID TEXT PRIMARY KEY, BaseVersion TEXT, MalwareID INTEGER, TeamID TEXT, Info TEXT);
            CREATE TABLE MalwareRuleSectionHash (RuleID TEXT PRIMARY KEY, BaseVersion TEXT, MalwareID INTEGER);
            CREATE TABLE MalwareRuleSectionHashData (SectionID INTEGER PRIMARY KEY, RuleID TEXT, Segment TEXT, Section TEXT, Size INTEGER, Hash TEXT);
            CREATE TABLE MalwareRuleYara (RuleID TEXT PRIMARY KEY, BaseVersion TEXT, MalwareID INTEGER, Category TEXT, YaraRule TEXT, YaraVersion TEXT);
            CREATE TABLE MalwareRuleYaraDependencies (Category TEXT, Dependency TEXT);
            CREATE TABLE ScanTargetPath (PathID TEXT PRIMARY KEY, PathPattern TEXT, RiskScore INTEGER, ScanDepthLimit INTEGER, EnumerationStrategy INTEGER, IsRootRequired INTEGER, BaseVersion TEXT, MinEngineFullVersion TEXT, MinEngineLiteVersion TEXT, MinSystemVersion TEXT, DetectionMethod INTEGER, Description TEXT);
            CREATE TABLE ScanExclusionPath (ID INTEGER PRIMARY KEY AUTOINCREMENT, ScanPathID TEXT, ExclusionPatterns TEXT, ExclusionDescription TEXT, BaseVersion TEXT);

            INSERT INTO Metadata VALUES ('test-1', 1, '2026-01-01');
            INSERT INTO Malware VALUES ({malware_id}, 'TestMalware', 'trojan', 'https://example.invalid/test');
            INSERT INTO MalwareRuleHash VALUES ('H1', 'test', {malware_id}, {size}, '{hash}');
            INSERT INTO MalwareRulePath VALUES ('P1', 'test', {malware_id}, '{evil_dir}', '', '');
            INSERT INTO MalwareRuleLaunchAgent VALUES ('L1', 'test', {malware_id}, 'com\\.evil\\.agent', '');
            INSERT INTO MalwareRuleChromeExtension VALUES ('C1', 'test', {malware_id}, '{extension_id}', '');
            INSERT INTO ScanTargetPath VALUES ('T1', '{library}', 70, 10, 0, 0, 'test', '', '', '', 15, 'test target');
            ",
            malware_id = malware_id,
            size = payload.len(),
            hash = hash,
            evil_dir = evil_dir.to_string_lossy(),
            library = library.to_string_lossy(),
            extension_id = extension_id
        ));

        fs::create_dir_all(self.home.join("Library/Caches")).unwrap();
        fs::write(self.home.join("Library/Caches/bad.bin"), payload).unwrap();
        fs::create_dir_all(self.home.join("Library/EvilDir")).unwrap();

        fs::create_dir_all(launch_agent.parent().unwrap()).unwrap();
        let mut dictionary = plist::Dictionary::new();
        dictionary.insert(
            "Label".to_string(),
            plist::Value::String("com.evil.agent".to_string()),
        );
        dictionary.insert(
            "Program".to_string(),
            plist::Value::String("/bin/true".to_string()),
        );
        plist::Value::Dictionary(dictionary)
            .to_file_xml(&launch_agent)
            .unwrap();

        let manifest = self.home.join(format!(
            "Library/Application Support/Google/Chrome/Default/Extensions/{}/1.0/manifest.json",
            extension_id
        ));
        fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        fs::write(&manifest, br#"{"name":"Bad","version":"1.0"}"#).unwrap();
    }

    fn corpus(&self) -> PantherCorpus {
        PantherCorpus::load(&self.corpus.to_string_lossy(), &self.home, false).unwrap()
    }
}

fn sha256(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        hex.push_str(&format!("{:02x}", byte));
    }
    hex
}

fn ensure_bundled_resources() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let resources = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../Sources/MacLeanCore/Resources");
        std::env::set_var("MACLEAN_RESOURCES", resources);
    });
}

#[test]
fn hash_path_launch_and_extension_rules() {
    let fixture = Fixture::new();
    let payload = b"not-really-malware";
    fixture.create(payload, 1);

    let corpus = fixture.corpus();
    assert_eq!(corpus.info.hash_rules, 1);
    assert_eq!(corpus.info.path_rules, 1);
    assert_eq!(corpus.info.launch_agent_rules, 1);
    assert_eq!(corpus.info.chrome_extension_rules, 1);
    assert_eq!(corpus.info.scan_targets, 1);

    let mut configuration = ScanConfiguration::fast();
    configuration.scan_option.insert(ScanOption::CHROME_EXTENSIONS);
    configuration.max_enumeration_depth = 10;
    let result = CorpusScanner::new(&corpus, &configuration, &fixture.home, None, None).scan(&[]);

    let kinds: std::collections::HashSet<&str> = result
        .findings
        .iter()
        .map(|finding| finding.kind.as_str())
        .collect();
    assert!(kinds.contains("malware-hash"));
    assert!(kinds.contains("malware-path"));
    assert!(kinds.contains("malware-launch-item"));
    assert!(kinds.contains("malware-chrome-extension"));
    assert!(result
        .findings
        .iter()
        .all(|finding| finding.severity == Severity::High));
}

#[test]
fn scans_explicit_file_target() {
    ensure_bundled_resources();
    let fixture = Fixture::new();
    fixture.create(b"payload", 1);
    let file = fixture.home.join("Library/Caches/explicit-target.bin");
    fs::write(&file, b"YARANEEDLE").unwrap();
    fixture.exec(
        "INSERT INTO MalwareRuleYara VALUES ('Y2', 'test', 1, 'macho', 'rule ExplicitYara { strings: $a = \"YARANEEDLE\" condition: $a }', '');",
    );

    let corpus = fixture.corpus();
    let configuration =
        ScanConfiguration::protected_with_directories(&[file.to_string_lossy().into_owned()]);
    let result = CorpusScanner::new(
        &corpus,
        &configuration,
        &fixture.home,
        Some(true),
        Some(fixture.home.join("yara-cache")),
    )
    .scan(&[file]);

    assert!(result
        .findings
        .iter()
        .any(|finding| finding.kind == "malware-yara"));
}

#[test]
fn section_hash_rule_matches_macho() {
    let system = Path::new("/usr/bin/true");
    if !system.exists() {
        return;
    }
    let fixture = Fixture::new();
    fixture.create(b"payload", 1);
    let bin = fixture.home.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let copy = bin.join("true");
    fs::copy(system, &copy).unwrap();

    let info = macho::analyze(&copy, None, false).expect("mach-o");
    let section = info
        .sections
        .iter()
        .find(|section| section.section == "__text")
        .or_else(|| info.sections.first())
        .expect("section");

    fixture.exec(&format!(
        "
        INSERT INTO MalwareRuleSectionHash VALUES ('S1', 'test', 1);
        INSERT INTO MalwareRuleSectionHashData VALUES (1, 'S1', '{}', '{}', {}, '{}');
        INSERT INTO ScanTargetPath VALUES ('T2', '{}', 70, 2, 0, 0, 'test', '', '', '', 15, '');
        ",
        section.segment,
        section.section,
        section.size,
        section.hash,
        bin.to_string_lossy()
    ));

    let corpus = fixture.corpus();
    let mut configuration = ScanConfiguration::fast();
    configuration.max_enumeration_depth = 3;
    let result = CorpusScanner::new(&corpus, &configuration, &fixture.home, None, None).scan(&[]);
    assert!(result
        .findings
        .iter()
        .any(|finding| finding.kind == "malware-section"));
}

#[test]
fn corpus_yara_rule_match() {
    ensure_bundled_resources();
    let fixture = Fixture::new();
    fixture.create(b"payload", 1);
    fs::write(
        fixture.home.join("Library/Caches/yara\nneedle 数据.bin"),
        b"prefix YARANEEDLE suffix",
    )
    .unwrap();
    fixture.exec(
        "INSERT INTO MalwareRuleYara VALUES ('Y1', 'test', 1, 'macho', 'rule TestYara { strings: $a = \"YARANEEDLE\" condition: $a }', '');",
    );

    let corpus = fixture.corpus();
    let mut configuration = ScanConfiguration::fast();
    configuration.max_enumeration_depth = 10;
    let result = CorpusScanner::new(
        &corpus,
        &configuration,
        &fixture.home,
        Some(true),
        Some(fixture.home.join("yara-cache")),
    )
    .scan(&[]);
    assert!(result
        .findings
        .iter()
        .any(|finding| finding.kind == "malware-yara"));
    assert!(result.yara.is_some());
}

#[test]
fn exclusions_skip_path_rules() {
    let fixture = Fixture::new();
    fixture.create(b"payload", 1);
    let evil_dir = fixture.home.join("Library/EvilDir");
    fixture.exec(&format!(
        "INSERT INTO ScanExclusionPath (ScanPathID, ExclusionPatterns) VALUES ('T1', '{}');",
        evil_dir.to_string_lossy()
    ));

    let corpus = fixture.corpus();
    let configuration = ScanConfiguration::fast();
    let result = CorpusScanner::new(&corpus, &configuration, &fixture.home, None, None).scan(&[]);
    assert!(!result
        .findings
        .iter()
        .any(|finding| finding.kind == "malware-path"));
    assert!(result
        .findings
        .iter()
        .any(|finding| finding.kind == "malware-hash"));
}
