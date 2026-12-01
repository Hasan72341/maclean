//! Cleanup rules for particular apps and tools: the caches, logs and leftovers
//! each one keeps in its own place, which the general sweeps of
//! `~/Library/Caches` and `~/Library/Logs` never reach. Each rule names the
//! programs that use its files; while one runs, or when that cannot be told,
//! the rule is left alone, at the scan and again just before removing.
use crate::models::{JunkCategory, Risk};
use crate::rule_filters::Filter;
use crate::rules::{new_rule, JunkRule, Keep, Location, RuleMode};

pub(crate) const XCODE: &[&str] = &["Xcode", "xcodebuild", "xctest", "XCTRunner", "XCBBuildService", "swift-frontend"];
/// CoreSimulatorService and simdiskimaged outlive Simulator, so they do not
/// count; a booted device runs `launchd_sim`.
pub(crate) const SIMULATOR: &[&str] = &["Xcode", "Simulator", "xcodebuild", "xctest", "XCTRunner", "simctl", "launchd_sim"];
pub(crate) const CHROME: &[&str] = &["Google Chrome", "Google Chrome Helper", "com.google.Chrome"];
/// For a simulator's own files, whose device is checked to be shut down.
const SIMULATOR_APPS: &[&str] = &["Xcode", "Simulator", "xcodebuild", "xctest", "XCTRunner", "simctl"];
const CODEX: &[&str] = &["Codex", "ChatGPT", "codex", "com.openai.codex", "com.openai.chat"];

/// The rebuildable parts of a Chromium profile.
const PROFILE_CACHES: &[&str] = &["Application Cache", "Code Cache", "GPUCache", "DawnCache", "GrShaderCache", "GraphiteDawnCache"];
/// The rebuildable parts beside a Chromium browser's profiles.
const BROWSER_ROOT_CACHES: &[&str] = &["component_crx_cache", "ShaderCache", "GrShaderCache", "GraphiteDawnCache", "Crashpad/completed"];
/// The caches of an Electron app's own folder.
const ELECTRON_CACHES: &[&str] = &["Cache", "Code Cache", "GPUCache", "DawnGraphiteCache", "DawnWebGPUCache"];

fn paths(base: &str, leaves: &[&str]) -> Vec<String> {
    leaves.iter().map(|leaf| format!("{}/{}", base, leaf)).collect()
}

fn owned(id: &str, title: &str, category: JunkCategory, mode: RuleMode, places: Vec<String>, owners: &[&str]) -> JunkRule {
    JunkRule {
        owners: owners.iter().map(|owner| owner.to_string()).collect(),
        ..new_rule(id, title, category, Location::HomeEach(places), mode)
    }
}

fn contents(id: &str, title: &str, category: JunkCategory, places: Vec<String>, owners: &[&str]) -> JunkRule {
    owned(id, title, category, RuleMode::Contents, places, owners)
}

fn whole(id: &str, title: &str, category: JunkCategory, places: Vec<String>, owners: &[&str]) -> JunkRule {
    owned(id, title, category, RuleMode::Whole, places, owners)
}

fn list(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| item.to_string()).collect()
}

fn older_than(hours: u32, rule: JunkRule) -> JunkRule {
    JunkRule { min_age_hours: Some(hours), ..rule }
}

fn caution(rule: JunkRule) -> JunkRule {
    JunkRule { risk: Risk::Caution, autoselect: false, ..rule }
}

fn filtered(filter: Filter, rule: JunkRule) -> JunkRule {
    JunkRule { filter: Some(filter), ..rule }
}

/// A cache the tool `id` cleans itself.
fn tool(id: &str, title: &str, owners: &[&str], autoselect: bool) -> JunkRule {
    JunkRule {
        owners: list(owners),
        autoselect,
        ..new_rule(id, title, JunkCategory::Dev, Location::Tool(id.to_string()), RuleMode::Whole)
    }
}

fn keeping(newest: usize, links: &[&str], needs_current: bool, rule: JunkRule) -> JunkRule {
    JunkRule {
        keep: Some(Keep { newest, links: list(links), needs_current, named_by: Vec::new() }),
        ..rule
    }
}

const DAY: u32 = 24;

pub fn rules() -> Vec<JunkRule> {
    use JunkCategory::{Ai, Browser, Dev, System, Updates};
    let support = "Library/Application Support";
    let mut rules: Vec<JunkRule> = Vec::new();

    // What tools clean themselves. Docker's local build cache folder goes
    // directly, before the tool's rule claims the folder around it.
    rules.push(contents("docker-buildx-cache", "Docker Buildx local cache", Dev, list(&[".docker/buildx/cache"]), &["cmdline~buildkitd", "cmdline~docker buildx"]));
    rules.push(tool("tool-docker", "Docker build cache older than a week", &[], true));
    rules.push(tool("tool-tart", "Tart images unused for a month", &["tart"], true));
    rules.push(tool("tool-conda", "conda downloads and index cache", &["conda", "cmdline~/bin/conda"], true));
    rules.push(tool("tool-nix", "Nix store paths nothing uses", &["nix", "nix-store", "nix-build", "nix-daemon"], false));
    rules.push(tool("tool-pnpm-store", "pnpm packages no project uses", &["pnpm", "cmdline~/bin/pnpm", "cmdline~/pnpm.cjs"], true));
    rules.push(caution(tool("tool-go-modules", "Go module cache", &["go", "gopls"], false)));
    rules.push(tool("tool-go-build", "Go build cache", &[], true));
    // uv says nothing of what a prune frees: the cache's size is shown,
    // and only what disappears is counted.
    rules.push(tool("tool-uv", "uv cache (uv keeps what projects use)", &["uv", "uvx"], false));
    rules.push(tool("tool-bun", "Bun package cache", &["bun", "bunx"], true));
    rules.push(tool("tool-pip", "pip download cache", &["pip", "pip3", "cmdline~/bin/pip"], true));

    // Xcode and the simulators.
    rules.push(contents("xcode-build-products", "Xcode build products", Dev, list(&["Library/Developer/Xcode/Products"]), XCODE));
    rules.push(filtered(Filter::ShutDownSimulator, contents(
        "simulator-device-tmp",
        "Simulator temporary files",
        Dev,
        list(&["Library/Developer/CoreSimulator/Devices/*/data/tmp"]),
        SIMULATOR_APPS,
    )));
    rules.push(filtered(Filter::ShutDownSimulator, contents(
        "simulator-device-caches",
        "Simulator device caches",
        Dev,
        paths(
            "Library/Developer/CoreSimulator/Devices/*/data",
            &[
                "private/var/MobileAsset/AssetsV2",
                "var/db/diagnostics",
                "var/db/uuidtext",
                "Library/Caches",
                "Library/Application Support/PRBPosterExtensionDataStore",
            ],
        ),
        SIMULATOR_APPS,
    )));
    rules.push(contents(
        "clang-module-cache",
        "Clang module cache",
        Dev,
        list(&["$DARWIN_USER_CACHE_DIR/clang"]),
        &["Xcode", "xcodebuild", "xctest", "XCTRunner", "XCBBuildService", "swift-frontend", "clang", "clangd", "swiftc", "sourcekit-lsp", "SourceKitService"],
    ));
    rules.push(older_than(
        DAY,
        whole("instruments-traces", "Unsaved Instruments traces", Dev, list(&["$TMPDIR/instruments*.ktrace"]), &["Instruments", "cmdline~/instruments.app/"]),
    ));

    // Editors.
    rules.push(contents(
        "vscode-web-storage",
        "VS Code web storage caches",
        Dev,
        list(&["Library/Application Support/Code/WebStorage/*/CacheStorage"]),
        &["com.microsoft.VSCode", "Code"],
    ));
    rules.push(contents(
        "cursor-extra-caches",
        "Cursor web and GPU caches",
        Ai,
        list(&[
            "Library/Application Support/Cursor/WebStorage/*/CacheStorage",
            "Library/Application Support/Cursor/DawnGraphiteCache",
            "Library/Application Support/Cursor/DawnWebGPUCache",
        ]),
        &["Cursor"],
    ));
    rules.push(contents(
        "zed-node-cache",
        "Zed Node.js cache",
        Dev,
        list(&["Library/Application Support/Zed/node/cache", "Library/Application Support/Zed/node/node-v*/cache"]),
        &["Zed", "zed", "dev.zed.Zed"],
    ));
    rules.push(contents(
        "codebuddy-caches",
        "CodeBuddy caches",
        Ai,
        paths(&format!("{}/CodeBuddyExtension", support), &["Cache", "logs"])
            .into_iter()
            .chain(paths(
                &format!("{}/CodeBuddy CN", support),
                &["Cache", "CachedData", "CachedExtensionVSIXs", "Code Cache", "GPUCache", "DawnGraphiteCache", "DawnWebGPUCache", "logs"],
            ))
            .collect(),
        &["CodeBuddy", "CodeBuddy CN", "WorkBuddy"],
    ));

    // Chat and meeting apps.
    rules.push(contents(
        "notion-web-caches",
        "Notion web caches",
        System,
        paths(&format!("{}/Notion/Partitions/*", support), &["Cache", "Code Cache"]),
        &["Notion", "notion.id"],
    ));
    rules.push(contents(
        "wechat-caches",
        "WeChat logs and web caches",
        System,
        list(&[
            "Library/Containers/com.tencent.xinWeChat/Data/Documents/app_data/log",
            "Library/Containers/com.tencent.xinWeChat/Data/.wxapplet/WMPF",
            "Library/Containers/com.tencent.xinWeChat/Data/Documents/app_data/radium/web/profiles/*/Cache",
            "Library/Containers/com.tencent.xinWeChat/Data/Documents/app_data/radium/web/profiles/*/Service Worker/CacheStorage",
        ]),
        &["WeChat", "WeChatAppEx", "com.tencent.xinWeChat"],
    ));
    rules.push(contents(
        "wecom-caches",
        "WeCom logs and web caches",
        System,
        std::iter::once("Library/Containers/com.tencent.WeWorkMac/Data/Library/Application Support/WXWork/Log".to_string())
            .chain(["Default", "wew_*"].iter().flat_map(|profile| {
                paths(
                    &format!("Library/Containers/com.tencent.WeWorkMac/Data/Documents/cefcache/{}", profile),
                    &["Cache", "Code Cache", "GPUCache", "Service Worker/CacheStorage"],
                )
            }))
            .collect(),
        &["企业微信", "WeCom", "WXWork", "WeComAgent", "wecom-agent", "com.tencent.WeWorkMac"],
    ));
    rules.push(contents(
        "discord-caches",
        "Discord caches",
        System,
        list(&[
            "Library/Application Support/discord/Cache",
            "Library/Application Support/legcord/Cache",
            "Library/Application Support/vesktop/sessionData/Cache",
            "Library/Application Support/vesktop/sessionData/Code Cache",
        ]),
        &["Discord", "Legcord", "Vesktop"],
    ));
    rules.push(contents("slack-cache", "Slack cache", System, list(&["Library/Application Support/Slack/Cache"]), &["Slack"]));
    rules.push(contents(
        "teams-classic-caches",
        "Microsoft Teams (classic) caches",
        System,
        paths(&format!("{}/Microsoft/Teams", support), &["Cache", "Application Cache", "Code Cache", "GPUCache", "logs", "tmp"]),
        &["Microsoft Teams", "Microsoft Teams classic"],
    ));
    rules.push(contents(
        "dingtalk-logs",
        "DingTalk logs",
        System,
        list(&["Library/Application Support/iDingTalk/log", "Library/Application Support/iDingTalk/holmeslogs"]),
        &["DingTalk"],
    ));

    // Design, video and 3D.
    rules.push(contents(
        "adobe-media-cache-files",
        "Adobe media cache files",
        System,
        list(&["Library/Application Support/Adobe/Common/Media Cache Files"]),
        &[
            "Adobe Premiere Pro*",
            "After Effects",
            "Adobe After Effects*",
            "Adobe Media Encoder*",
            "Adobe Audition*",
            "Adobe Prelude*",
            "Adobe Character Animator*",
            "Adobe Premiere Elements*",
            "Adobe Premiere Rush*",
        ],
    ));
    rules.push(contents(
        "figma-caches",
        "Figma caches",
        System,
        paths(&format!("{}/Figma/DesktopProfile/v*", support), ELECTRON_CACHES),
        &["Figma", "figma_agent", "com.figma.Desktop"],
    ));
    rules.push(contents("sketch-cache", "Sketch cache", System, list(&["Library/Application Support/com.bohemiancoding.sketch3/cache"]), &["Sketch"]));
    rules.push(whole(
        "jianyingpro-caches",
        "JianyingPro generated caches",
        System,
        paths(
            "Movies/JianyingPro/User Data/Cache",
            &["recognize", "frameThumbnail", "audioWave", "AlgorithmCache", "ILASDKDB", "ttsTemp", "tmp"],
        ),
        &["VideoFusion-macOS"],
    ));
    rules.push(contents("davinci-cacheclip", "DaVinci Resolve render cache", System, list(&["Movies/CacheClip"]), &["Resolve"]));

    // Other apps.
    rules.push(caution(filtered(Filter::OlderFusionBuilds, contents(
        "fusion-old-versions",
        "Old Autodesk Fusion versions",
        Updates,
        list(&["Library/Application Support/Autodesk/webdeploy/production"]),
        crate::in_use::AUTODESK,
    ))));
    rules.push(filtered(Filter::StaleDownloadSegments, contents(
        "neatdm-stale-downloads",
        "Abandoned Neat Download Manager downloads",
        System,
        list(&["Library/Application Support/com.NeatDownloadManager"]),
        &["NeatDM", "Neat Download Manager"],
    )));
    rules.push(contents(
        "wondershare-installer",
        "Wondershare installer leftovers",
        Updates,
        list(&["Library/Application Support/com.wondershare.Installer"]),
        &["cmdline~com.wondershare.installer", "cmdline~wondershare helper"],
    ));
    rules.push(contents(
        "futu-update-downloads",
        "Futu NiuNiu update downloads",
        Updates,
        list(&["Library/Containers/cn.futu.niuniu.nx/Data/Library/Application Support/LiveUpdate/mac_qtnn"]),
        &["FTNN", "cn.futu.niuniu.nx"],
    ));
    rules.push(contents("quark-video-cache", "Quark video cache", System, list(&["Library/Application Support/Quark/Cache/videoCache"]), &["Quark"]));
    rules.push(contents(
        "folo-cache",
        "Folo cache",
        System,
        list(&["Library/Containers/is.follow/Data/Library/Application Support/Folo/Cache/Cache_Data"]),
        &["Folo", "is.follow"],
    ));
    rules.push(contents("spacedrive-thumbnails", "Spacedrive thumbnails", System, list(&["Library/Application Support/spacedrive/thumbnails"]), &["Spacedrive"]));
    rules.push(contents("kaku-cache", "Kaku cache", System, list(&[".cache/kaku"]), &["Kaku", "kaku"]));
    rules.push(whole(
        "podcasts-temp-media",
        "Podcasts streamed media",
        System,
        paths(
            "Library/Containers/com.apple.podcasts/Data/tmp",
            &["StreamedMedia", "*.heic", "*.img", "*CFNetworkDownload*.tmp"],
        ),
        &["Podcasts", "com.apple.podcasts"],
    ));
    rules.push(contents(
        "qqmusic-caches",
        "QQ Music caches",
        System,
        paths(
            "Library/Containers/com.tencent.QQMusicMac/Data/Library/Application Support/QQMusicMac",
            &["iRRCache", "iLog", "iCache", "iTemp"],
        ),
        &["QQMusic", "com.tencent.QQMusicMac"],
    ));
    rules.push(contents(
        "tencent-video-caches",
        "Tencent Video caches",
        System,
        paths(
            "Library/Containers/com.tencent.tenvideo/Data/Library/Application Support",
            &["Upgrade", "VideoNative", "documentCache"],
        ),
        &["QQLive", "TencentVideo", "com.tencent.tenvideo"],
    ));
    rules.push(contents(
        "senplayer-video-cache",
        "SenPlayer video cache",
        System,
        list(&["Library/Containers/com.wuziqi.SenPlayer/Data/tmp/videoCache"]),
        &["SenPlayer", "com.wuziqi.SenPlayer"],
    ));
    rules.push(contents(
        "stremio-cache",
        "Stremio server cache",
        System,
        list(&["Library/Application Support/stremio/stremio-server/stremio-cache"]),
        &["stremio", "Stremio"],
    ));
    rules.push(contents(
        "steam-caches",
        "Steam caches and logs",
        System,
        paths(&format!("{}/Steam", support), &["htmlcache", "appcache", "depotcache", "steamapps/shadercache", "logs"]),
        &["steam_osx", "Steam", "steamwebhelper"],
    ));
    rules.push(contents(
        "game-launcher-caches",
        "Game launcher caches",
        System,
        list(&[
            "Library/Application Support/Battle.net/Cache",
            "Library/Application Support/minecraft/logs",
            "Library/Application Support/minecraft/crash-reports",
            "Library/Application Support/minecraft/webcache",
            "Library/Application Support/minecraft/webcache2",
            "Library/Application Support/PCSX2/cache",
            "Library/Application Support/rpcs3/logs",
        ]),
        &["Battle.net", "Minecraft", "PCSX2", "rpcs3", "cmdline~/minecraft/"],
    ));
    rules.push(contents(
        "lunar-client-caches",
        "Lunar Client caches",
        System,
        list(&[
            ".lunarclient/game-cache",
            ".lunarclient/launcher-cache",
            ".lunarclient/logs",
            ".lunarclient/offline/*/logs",
            ".lunarclient/offline/files/*/logs",
        ]),
        &["Lunar Client"],
    ));
    rules.push(whole(
        "shell-leftovers",
        "Shell history and completion leftovers",
        System,
        list(&[".zcompdump*", ".lesshst", ".viminfo.tmp", ".wget-hsts"]),
        &[],
    ));
    rules.push(contents("tool-logs", "Cacher and Kite logs", System, list(&[".cacher/logs", ".kite/logs"]), &[]));
    rules.push(contents(
        "wetype-caches",
        "WeType image cache and dictionary updates",
        System,
        paths(&format!("{}/WeType", support), &["com.onevcat.Kingfisher.ImageCache.WeType", "DictUpdate"]),
        &[],
    ));
    rules.push(contents(
        "mihomo-party-caches",
        "mihomo-party caches",
        System,
        paths(&format!("{}/mihomo-party", support), &["Cache", "Code Cache", "GPUCache", "DawnGraphiteCache", "DawnWebGPUCache", "logs"]),
        &["mihomo-party"],
    ));
    rules.push(older_than(
        3 * DAY,
        whole(
            "updater-leftovers",
            "Downloaded app updates",
            Updates,
            ["LarkShell", "LarkInternational"]
                .iter()
                .flat_map(|app| {
                    paths(&format!("{}/{}/update/update_downloading", support, app), &["*.zip", "*.dmg", "*.pkg", "*.ZIP", "*.DMG", "*.PKG", "*.Zip", "*.Dmg", "*.Pkg"])
                })
                .chain(list(&[
                    "Library/Application Support/Citro Labs/EgoUpdater/crx_cache/*",
                    "Library/Application Support/Tabbit/TabbitUpdater/crx_cache/*",
                ]))
                .collect(),
            &[],
        ),
    ));

    // Browsers: the profile caches next to each browser's profiles.
    rules.push(contents(
        "chrome-profile-caches",
        "Google Chrome profile caches",
        Browser,
        paths(&format!("{}/Google/Chrome/*", support), PROFILE_CACHES)
            .into_iter()
            .chain(paths(&format!("{}/Google/Chrome", support), BROWSER_ROOT_CACHES))
            .chain(paths(
                &format!("{}/Google/Chrome", support),
                &["OptGuideOnDeviceModel", "OptGuideOnDeviceClassifierModel", "optimization_guide_model_store"],
            ))
            .collect(),
        CHROME,
    ));
    // Service worker caches, but the offline copies of work sites.
    for (id, title, profiles, owners) in [
        ("chrome-service-workers", "Google Chrome service worker caches", &["Library/Application Support/Google/Chrome/*"][..], CHROME),
        ("arc-service-workers", "Arc service worker caches", &["Library/Application Support/Arc/*", "Library/Application Support/Arc/User Data/*"][..], &["Arc", "company.thebrowser.Browser"][..]),
        ("brave-service-workers", "Brave service worker caches", &["Library/Application Support/BraveSoftware/Brave-Browser/*"][..], &["Brave Browser", "com.brave.Browser"][..]),
        ("vivaldi-service-workers", "Vivaldi service worker caches", &["Library/Application Support/Vivaldi/*"][..], &["Vivaldi", "com.vivaldi.Vivaldi"][..]),
        ("dia-service-workers", "Dia service worker caches", &["Library/Application Support/Dia/User Data/*"][..], &["Dia", "company.thebrowser.dia"][..]),
        (
            "feishu-service-workers",
            "Feishu and Lark service worker caches",
            &[
                "Library/Application Support/LarkShell/aha/users/*/profile_explorer",
                "Library/Application Support/LarkInternational/aha/users/*/profile_explorer",
                "Library/Containers/com.bytedance.macos.feishu/Data/Library/Application Support/LarkShell/aha/users/*/profile_explorer",
                "Library/Application Support/LarkShell/iron/users/*/profile_main",
                "Library/Application Support/LarkInternational/iron/users/*/profile_main",
                "Library/Containers/com.bytedance.macos.feishu/Data/Library/Application Support/LarkShell/iron/users/*/profile_main",
            ][..],
            &["Feishu", "Lark", "cmdline~/feishu.app/", "cmdline~/lark.app/"][..],
        ),
        ("notion-service-workers", "Notion service worker caches", &["Library/Application Support/Notion/Partitions/*"][..], &["Notion", "notion.id"][..]),
        ("antigravity-service-workers", "Antigravity service worker caches", &[".gemini/antigravity-browser-profile/Default"][..], &["Antigravity", "cmdline~antigravity-browser-profile"][..]),
        ("devtools-mcp-service-workers", "Chrome DevTools MCP service worker caches", &[".cache/chrome-devtools-mcp/chrome-profile/Default"][..], &["cmdline~chrome-devtools-mcp"][..]),
    ] {
        rules.push(filtered(
            Filter::ServiceWorkerSites,
            whole(id, title, Browser, profiles.iter().map(|profile| format!("{}/Service Worker/CacheStorage/*/*", profile)).collect(), owners),
        ));
    }
    rules.push(contents(
        "google-updater-cache",
        "Google Updater downloads",
        Updates,
        list(&["Library/Application Support/Google/GoogleUpdater/crx_cache"]),
        &["GoogleUpdater"],
    ));
    rules.push(whole(
        "google-updater-old",
        "Old Google Updater versions",
        Updates,
        list(&["Library/Application Support/Google/GoogleUpdater/*.old"]),
        &["GoogleUpdater"],
    ));
    rules.push(contents(
        "arc-profile-caches",
        "Arc profile caches",
        Browser,
        ["Arc", "Arc/User Data"]
            .iter()
            .flat_map(|root| {
                paths(&format!("{}/{}/*", support, root), &["Code Cache", "GPUCache", "DawnCache", "GrShaderCache", "GraphiteDawnCache"])
                    .into_iter()
                    .chain(paths(&format!("{}/{}", support, root), &["ShaderCache", "GrShaderCache", "GraphiteDawnCache", "Crashpad/completed"]))
            })
            .chain(paths(&format!("{}/Arc/User Data", support), &["component_crx_cache", "extensions_crx_cache"]))
            .collect(),
        &["Arc", "company.thebrowser.Browser"],
    ));
    rules.push(contents(
        "dia-caches",
        "Dia caches",
        Browser,
        paths("Library/Caches/Dia/User Data/*", &["Cache", "Code Cache"])
            .into_iter()
            .chain(paths(&format!("{}/Dia/User Data/*", support), &["DawnGraphiteCache", "DawnWebGPUCache", "GPUCache"]))
            .chain(paths(
                &format!("{}/Dia/User Data", support),
                &["GraphiteDawnCache", "GPUPersistentCache", "component_crx_cache", "extensions_crx_cache"],
            ))
            .collect(),
        &["Dia", "company.thebrowser.dia"],
    ));
    rules.push(contents(
        "brave-profile-caches",
        "Brave profile caches",
        Browser,
        paths(&format!("{}/BraveSoftware/Brave-Browser/*", support), PROFILE_CACHES)
            .into_iter()
            .chain(paths(&format!("{}/BraveSoftware/Brave-Browser", support), BROWSER_ROOT_CACHES))
            .collect(),
        &["Brave Browser", "com.brave.Browser"],
    ));
    rules.push(contents(
        "vivaldi-profile-caches",
        "Vivaldi profile caches",
        Browser,
        paths(&format!("{}/Vivaldi/*", support), &["Code Cache", "GPUCache", "DawnCache", "GrShaderCache", "GraphiteDawnCache"])
            .into_iter()
            .chain(paths(&format!("{}/Vivaldi", support), &["ShaderCache", "GrShaderCache", "GraphiteDawnCache", "Crashpad/completed"]))
            .collect(),
        &["Vivaldi", "com.vivaldi.Vivaldi"],
    ));
    rules.push(contents(
        "helium-caches",
        "Helium caches",
        Browser,
        paths(&format!("{}/net.imput.helium/*", support), &["GPUCache", "Application Cache"])
            .into_iter()
            .chain(paths(
                &format!("{}/net.imput.helium", support),
                &["component_crx_cache", "extensions_crx_cache", "GrShaderCache", "GraphiteDawnCache", "ShaderCache"],
            ))
            .collect(),
        &["Helium", "net.imput.helium"],
    ));
    rules.push(contents(
        "yandex-browser-caches",
        "Yandex Browser caches",
        Browser,
        paths(&format!("{}/Yandex/YandexBrowser/*", support), &["GPUCache"])
            .into_iter()
            .chain(paths(&format!("{}/Yandex/YandexBrowser", support), &["ShaderCache", "GrShaderCache", "GraphiteDawnCache"]))
            .collect(),
        &["Yandex"],
    ));
    rules.push(contents(
        "qq-browser-caches",
        "QQ Browser caches",
        Browser,
        paths(&format!("{}/QQBrowser3/*", support), &["Code Cache", "GPUCache"])
            .into_iter()
            .chain(paths(&format!("{}/QQBrowser3", support), BROWSER_ROOT_CACHES))
            .collect(),
        &["QQBrowser3", "QQBrowser"],
    ));
    rules.push(contents(
        "browseros-caches",
        "BrowserOS caches",
        Browser,
        paths("Library/Caches/BrowserOS/*", &["Cache", "Code Cache"])
            .into_iter()
            .chain(paths(&format!("{}/BrowserOS/*", support), &["GPUCache", "DawnGraphiteCache", "DawnWebGPUCache"]))
            .chain(paths(
                &format!("{}/BrowserOS", support),
                &["ShaderCache", "GrShaderCache", "GraphiteDawnCache", "GPUPersistentCache", "component_crx_cache", "Crashpad/completed"],
            ))
            .collect(),
        &["BrowserOS", "BrowserOS Helper"],
    ));
    rules.push(contents(
        "ardia-caches",
        "Ardia caches",
        Browser,
        ["Default", "Profile *"]
            .iter()
            .flat_map(|profile| {
                paths(&format!("Library/Caches/com.ardia.browser/Chromium/{}", profile), &["Cache", "Code Cache"])
                    .into_iter()
                    .chain(paths(
                        &format!("{}/com.ardia.browser/Chromium/{}", support, profile),
                        &["GPUCache", "DawnGraphiteCache", "DawnWebGPUCache"],
                    ))
            })
            .chain(paths(
                &format!("{}/com.ardia.browser/Chromium", support),
                &["GraphiteDawnCache", "component_crx_cache", "extensions_crx_cache"],
            ))
            .collect(),
        &["Ardia", "com.ardia.browser"],
    ));
    rules.push(contents(
        "firefox-profile-caches",
        "Firefox profile caches",
        Browser,
        list(&["Library/Application Support/Firefox/Profiles/*/cache2"]),
        &["firefox", "Firefox", "org.mozilla.firefox"],
    ));
    for (id, title, app, framework, owners) in [
        ("chrome-old-versions", "Old Google Chrome versions", "Google Chrome.app", "Google Chrome Framework.framework", CHROME),
        ("edge-old-versions", "Old Microsoft Edge versions", "Microsoft Edge.app", "Microsoft Edge Framework.framework", &["Microsoft Edge", "com.microsoft.edgemac"][..]),
        ("brave-old-versions", "Old Brave versions", "Brave Browser.app", "Brave Browser Framework.framework", &["Brave Browser", "com.brave.Browser"][..]),
    ] {
        // Keep Current, its target and the newest other, which may be an
        // update staged for the next launch.
        let versions = format!("Applications/{}/Contents/Frameworks/{}/Versions/*", app, framework);
        rules.push(caution(keeping(
            1,
            &[],
            true,
            whole(id, title, Updates, vec![format!("/{}", versions), versions], owners),
        )));
    }
    rules.push(keeping(
        1,
        &[],
        false,
        whole(
            "edge-updater-old",
            "Old Microsoft Edge updater payloads",
            Updates,
            list(&["Library/Application Support/Microsoft/EdgeUpdater/apps/msedge-stable/*"]),
            &["Microsoft Edge", "com.microsoft.edgemac"],
        ),
    ));

    // macOS and its own apps.
    rules.push(contents(
        "office-temp-logs",
        "Word and Excel temporary files and logs",
        System,
        ["Word", "Excel"]
            .iter()
            .flat_map(|app| paths(&format!("Library/Containers/com.microsoft.{}/Data", app), &["tmp", "Library/Logs"]))
            .collect(),
        &["Microsoft Word", "Microsoft Excel", "com.microsoft.Word", "com.microsoft.Excel"],
    ));
    rules.push(contents("utm-temp", "UTM temporary files", System, list(&["Library/Containers/com.utmapp.UTM/Data/tmp"]), &["UTM", "com.utmapp.UTM"]));
    rules.push(whole("virtualbox-cache", "VirtualBox cache", System, list(&["VirtualBox VMs/.cache"]), &["VirtualBoxVM", "VBoxHeadless", "VirtualBox"]));
    rules.push(contents("vagrant-temp", "Vagrant temporary files", Dev, list(&[".vagrant.d/tmp"]), &["vagrant", "cmdline~/bin/vagrant"]));
    rules.push(filtered(Filter::GroupContainerCaches, contents(
        "group-container-caches",
        "Shared app container caches",
        System,
        paths("Library/Group Containers/*", &["tmp", "Library/tmp", "Caches", "Library/Caches"]),
        &[],
    )));
    rules.push(contents(
        "group-container-logs",
        "Shared app container logs",
        System,
        list(&[
            "Library/Group Containers/*/Logs",
            "Library/Group Containers/*/Library/Logs",
            "Library/Group Containers/group.com.apple.contentdelivery/Logs",
            "Library/Group Containers/group.com.apple.contentdelivery/Library/Logs",
        ]),
        &[],
    ));
    rules.push(older_than(
        1,
        contents(
            "handoff-clipboard",
            "Universal Clipboard leftovers",
            System,
            list(&["Library/Group Containers/group.com.apple.coreservices.useractivityd/shared-pasteboard"]),
            &[],
        ),
    ));
    rules.push(whole(
        "device-firmware",
        "Downloaded iPhone and iPad software",
        Updates,
        ["iPhone", "iPad", "iPod", "Apple TV"]
            .iter()
            .map(|device| format!("Library/iTunes/{} Software Updates/*.ipsw", device))
            .chain(list(&["Library/Group Containers/*.group.com.apple.configurator/**/*.ipsw"]))
            .collect(),
        &["Apple Configurator", "com.apple.configurator.ui"],
    ));
    rules.push(contents("user-diagnostic-reports", "Diagnostic reports", System, list(&["Library/DiagnosticReports", "Library/Logs/DiagnosticReports"]), &[]));
    rules.push(contents(
        "identity-suggestion-caches",
        "Identity and Siri suggestion caches",
        System,
        list(&["Library/IdentityCaches", "Library/Suggestions"]),
        &[],
    ));
    rules.push(whole(
        "contacts-photo-cache",
        "Contacts photo cache",
        System,
        list(&["Library/Application Support/AddressBook/Sources/*/Photos.cache"]),
        &["Contacts", "com.apple.AddressBook"],
    ));
    rules.push(contents(
        "messages-preview-caches",
        "Messages preview caches",
        System,
        list(&["Library/Messages/StickerCache", "Library/Messages/Caches/Previews/Attachments", "Library/Messages/Caches/Previews/StickerCache"]),
        &[],
    ));
    rules.push(contents(
        "apple-container-temp",
        "Apple service temporary files",
        System,
        [
            "com.apple.mediaanalysisd",
            "com.apple.configurator.xpc.InternetService",
            "com.apple.wallpaper.extension.aerials",
            "com.apple.geod",
            "com.apple.AppleMediaServicesUI.UtilityExtension",
        ]
        .iter()
        .map(|container| format!("Library/Containers/{}/Data/tmp", container))
        .collect(),
        &[],
    ));
    rules.push(filtered(Filter::OldWallpaperRenders, contents(
        "wallpaper-old-renders",
        "Old rendered wallpapers",
        System,
        list(&["Library/Containers/com.apple.wallpaper.agent/Data/Library/Caches/com.apple.wallpaper.caches/extension-com.apple.wallpaper.extension.*"]),
        &[],
    )));
    rules.push(caution(whole(
        "incomplete-downloads",
        "Unfinished downloads",
        System,
        list(&["Downloads/*.download", "Downloads/*.crdownload", "Downloads/*.part"]),
        &[],
    )));
    rules.push(JunkRule {
        requires_root: true,
        ..caution(whole(
            "rosetta-update-cache",
            "Rosetta update download",
            Updates,
            list(&["/Library/Apple/usr/share/rosetta/rosetta_update_bundle"]),
            &[],
        ))
    });

    // Developer tools.
    rules.push(contents("github-cli-cache", "GitHub CLI cache", Dev, list(&[".cache/gh"]), &["gh"]));
    rules.push(contents("corepack-cache", "Corepack cache", Dev, list(&[".cache/node/corepack"]), &["corepack", "cmdline~/bin/corepack"]));
    rules.push(contents("pnpm-metadata", "pnpm metadata cache", Dev, list(&["Library/Caches/pnpm/metadata*"]), &["pnpm", "cmdline~/bin/pnpm", "cmdline~/pnpm.cjs"]));
    rules.push(contents("npm-logs", "npm logs and prebuilt binaries", Dev, list(&[".npm/_logs", ".npm/_prebuilds", ".tnpm/_cacache", ".tnpm/_logs"]), &[]));
    rules.push(whole(
        "pyinstaller-cache",
        "PyInstaller binary cache",
        Dev,
        list(&["Library/Application Support/pyinstaller/bincache*"]),
        &["pyinstaller", "cmdline~/bin/pyinstaller", "cmdline~-m pyinstaller"],
    ));
    rules.push(JunkRule {
        // Poetry's projects run from the interpreters in its virtualenvs.
        excludes: list(&["virtualenvs"]),
        ..contents(
            "python-tool-caches",
            "Python tool caches",
            Dev,
            list(&[".pyenv/cache", ".cache/poetry", ".cache/ruff", ".cache/mypy", ".pytest_cache"]),
            &[],
        )
    });
    rules.push(contents(
        "poetry-cache",
        "Poetry download cache",
        Dev,
        list(&["Library/Caches/pypoetry/artifacts", "Library/Caches/pypoetry/cache"]),
        &["poetry", "cmdline~/bin/poetry"],
    ));
    rules.push(contents("rustup-downloads", "rustup downloads", Dev, list(&[".rustup/downloads"]), &["rustup"]));
    rules.push(contents(
        "ruby-perl-caches",
        "Ruby and Perl build caches",
        Dev,
        list(&[".rbenv/cache", ".gem/specs", ".bundle/cache", ".cpan/build"]),
        &[],
    ));
    rules.push(whole("ruby-gem-downloads", "Downloaded Ruby gems", Dev, list(&[".gem/ruby/*/cache/*.gem"]), &[]));
    rules.push(contents("kubernetes-caches", "Kubernetes discovery caches", Dev, list(&[".kube/cache/discovery", ".kube/cache/http"]), &[]));
    rules.push(contents(
        "cloud-cli-logs",
        "Cloud tool logs and temporary files",
        Dev,
        list(&[".local/share/containers/storage/tmp", ".config/gcloud/logs", ".azure/logs"]),
        &[],
    ));
    rules.push(contents(
        "frontend-tool-caches",
        "Front-end build tool caches",
        Dev,
        list(&[
            ".cache/typescript",
            ".cache/electron",
            ".cache/node-gyp",
            ".node-gyp",
            ".turbo/cache",
            ".vite/cache",
            ".cache/vite",
            ".cache/webpack",
            ".parcel-cache",
            ".cache/eslint",
            ".cache/prettier",
        ]),
        &[],
    ));
    rules.push(contents(
        "mobile-dev-caches",
        "Expo and SwiftPM caches",
        Dev,
        list(&[
            ".cache/swift-package-manager",
            ".expo/expo-go",
            ".expo/android-apk-cache",
            ".expo/ios-simulator-app-cache",
            ".expo/native-modules-cache",
            ".expo/schema-cache",
            ".expo/template-cache",
            ".expo/versions-cache",
        ]),
        &[],
    ));
    rules.push(contents(
        "gradle-transient",
        "Gradle daemon logs and workers",
        Dev,
        list(&[".gradle/notifications", ".gradle/daemon", ".gradle/workers"]),
        &["cmdline~org.gradle.launcher.daemon", "cmdline~gradledaemon", "cmdline~gradle-launcher"],
    ));
    rules.push(caution(keeping(
        1,
        &[],
        false,
        whole(
            "jetbrains-toolbox-old",
            "Old JetBrains IDE versions",
            Dev,
            list(&["Library/Application Support/JetBrains/Toolbox/apps/*/ch-*/*"]),
            &["jetbrains-toolbox", "JetBrains Toolbox"],
        ),
    )));
    rules.push(older_than(
        2,
        whole(
            "automation-browser-profiles",
            "Leftover test browser profiles",
            Dev,
            list(&[
                "$TMPDIR/playwright_chromiumdev_profile-*",
                "$TMPDIR/puppeteer_dev_chrome_profile-*",
                "$TMPDIR/puppeteer_dev_firefox_profile-*",
            ]),
            &["cmdline~playwright_chromiumdev_profile-", "cmdline~puppeteer_dev_chrome_profile-", "cmdline~puppeteer_dev_firefox_profile-"],
        ),
    ));
    rules.push(contents(
        "dart-analysis-cache",
        "Dart analysis cache",
        Dev,
        list(&[".dartServer/.analysis-driver"]),
        &["dart", "dartvm", "dartaotruntime", "dart_aot_runtime", "analysis_server", "cmdline~analysis_server"],
    ));
    rules.push(contents(
        "misc-dev-caches",
        "Other developer tool caches",
        Dev,
        list(&[
            ".cache/bazel",
            ".cache/zig",
            ".cache/prisma",
            ".cache/opencode",
            ".cache/pre-commit",
            ".cache/curl",
            ".cache/wget",
            ".hex/cache",
            ".opam/download-cache",
        ]),
        &["bazel", "bazelisk", "zig", "cmdline~/prisma/build/", "opencode", "pre-commit"],
    ));
    rules.push(contents(
        "ci-tool-caches",
        "CI and infrastructure tool caches",
        Dev,
        list(&[
            ".cache/terraform",
            ".grafana/cache",
            ".jenkins/workspace/*/target",
            ".cache/gitlab-runner",
            ".github/cache",
            ".circleci/cache",
            ".sonar/cache",
        ]),
        &["terraform", "gitlab-runner", "cmdline~jenkins.war", "cmdline~sonar-scanner"],
    ));
    rules.push(JunkRule {
        // On the shell's completion path: open shells lose Tab completion.
        excludes: list(&["completions"]),
        ..contents("oh-my-zsh-cache", "Oh My Zsh cache", Dev, list(&[".oh-my-zsh/cache"]), &[])
    });
    rules.push(filtered(Filter::UnusedAgentBrowsers, contents(
        "agent-browser-old-chrome",
        "Old agent-browser Chrome builds",
        Ai,
        list(&[".agent-browser/browsers"]),
        &["cmdline~/.agent-browser/browsers/"],
    )));
    rules.push(contents(
        "postman-caches",
        "Postman caches",
        Dev,
        paths(&format!("{}/Postman/Partitions/*", support), &["Cache", "Code Cache"]),
        &["Postman", "Postman Helper", "com.postmanlabs.mac"],
    ));
    rules.push(older_than(
        7 * DAY,
        whole(
            "homebrew-service-logs",
            "Homebrew service logs",
            Dev,
            ["/opt/homebrew/var/log", "/usr/local/var/log"]
                .iter()
                .flat_map(|root| paths(root, &["*.log", "*.log.*", "*/*.log", "*/*.log.*"]))
                .collect(),
            &[],
        ),
    ));

    // AI apps and command-line tools.
    rules.push(keeping(
        1,
        &[
            ".local/bin/claude",
            ".local/bin/cursor-agent",
            ".local/bin/copilot",
            "Library/Application Support/Cursor/User/globalStorage/anysphere.cursor-agent-worker/agent-cli/.local/bin/cursor-agent",
        ],
        false,
        whole(
            "ai-cli-old-versions",
            "Old AI command-line tool versions",
            Ai,
            list(&[
                ".local/share/claude/versions/*",
                ".local/share/cursor-agent/versions/*",
                "Library/Application Support/Cursor/User/globalStorage/anysphere.cursor-agent-worker/agent-cli/.local/share/cursor-agent/versions/*",
                ".copilot/pkg/universal/*",
            ]),
            &[],
        ),
    ));
    rules.push(contents(
        "codex-web-caches",
        "Codex web caches",
        Ai,
        list(&[
            "Library/Caches/Codex/Default/Cache",
            "Library/Caches/Codex/Default/Code Cache",
            "Library/Caches/Codex/codex-browser-app/Cache",
            "Library/Caches/Codex/codex-browser-app/Code Cache",
            "Library/Caches/Codex/Default/Partitions/*/Cache",
            "Library/Caches/Codex/Default/Partitions/*/Code Cache",
        ]),
        CODEX,
    ));
    rules.push(keeping(
        1,
        &[".codex/packages/app-server-daemon/current"],
        false,
        whole(
            "codex-daemon-old",
            "Old Codex app-server releases",
            Ai,
            list(&[".codex/packages/app-server-daemon/releases/*"]),
            CODEX,
        ),
    ));
    rules.push(older_than(
        30 * DAY,
        contents(
            "codex-crash-reports",
            "Codex crash reports",
            Ai,
            list(&["Library/Application Support/Codex/Crashpad/pending"]),
            &["Codex", "ChatGPT", "com.openai.codex", "cmdline~application support/codex/crashpad"],
        ),
    ));
    rules.push(whole(
        "codex-stale-runtimes",
        "Unfinished Codex runtimes",
        Ai,
        paths(".cache/codex-runtimes", &["tmp*", "temp*", "incomplete*", "partial*", "*.tmp", "*.incomplete", "*-incomplete", "*.partial"]),
        CODEX,
    ));
    rules.push(older_than(
        30 * DAY,
        whole(
            "codex-marketplace-staging",
            "Abandoned Codex marketplace downloads",
            Ai,
            [".codex/.tmp/bundled-marketplaces", ".codex/.tmp/marketplaces/.staging"]
                .iter()
                .flat_map(|root| paths(root, &["marketplace-upgrade-*", "marketplace-add-*"]))
                .collect(),
            CODEX,
        ),
    ));
    rules.push(contents(
        "antigravity-caches",
        "Antigravity caches",
        Ai,
        paths(&format!("{}/Antigravity", support), ELECTRON_CACHES)
            .into_iter()
            .chain(paths(".gemini/antigravity-browser-profile/Default", ELECTRON_CACHES))
            .chain(paths(".gemini/antigravity-browser-profile", &["GraphiteDawnCache", "component_crx_cache", "extensions_crx_cache"]))
            .collect(),
        &["Antigravity", "cmdline~antigravity-browser-profile"],
    ));
    rules.push(contents(
        "t3code-preview-caches",
        "T3 Code preview caches",
        Ai,
        ["t3code-v2", "T3 Code (Alpha)"]
            .iter()
            .flat_map(|app| paths(&format!("{}/{}/Partitions/t3code-preview-*", support, app), &["Cache", "Code Cache"]))
            .collect(),
        &["cmdline~/t3 code"],
    ));
    rules.push(contents(
        "chrome-devtools-mcp-caches",
        "Chrome DevTools MCP browser caches",
        Ai,
        paths(
            ".cache/chrome-devtools-mcp/chrome-profile/Default",
            &["Cache", "Code Cache", "GPUCache", "DawnGraphiteCache", "DawnWebGPUCache", "DawnCache", "GrShaderCache", "GraphiteDawnCache"],
        )
        .into_iter()
        .chain(list(&[".cache/chrome-devtools-mcp/chrome-profile/GraphiteDawnCache"]))
        .collect(),
        &["cmdline~chrome-devtools-mcp"],
    ));
    rules.push(contents(
        "claude-desktop-extra-caches",
        "Claude desktop GPU and crash caches",
        Ai,
        paths(&format!("{}/Claude", support), &["Code Cache", "GPUCache", "DawnGraphiteCache", "DawnWebGPUCache", "sentry"]),
        // By bundle id: the Claude Code command is also called `claude`.
        &["com.anthropic.claudefordesktop"],
    ));
    rules.push(JunkRule {
        keep: Some(Keep {
            newest: 1,
            named_by: list(&["Library/Application Support/Claude/claude-code-vm/.sdk-version"]),
            ..Keep::default()
        }),
        ..whole(
            "claude-desktop-old-versions",
            "Old Claude Code versions inside Claude desktop",
            Ai,
            list(&["Library/Application Support/Claude/claude-code/*", "Library/Application Support/Claude/claude-code-vm/*"]),
            &["com.anthropic.claudefordesktop"],
        )
    });
    rules.push(contents(
        "filo-caches",
        "Filo caches",
        Ai,
        paths(&format!("{}/Filo/production", support), ELECTRON_CACHES),
        &["Filo"],
    ));
    rules.push(contents(
        "qoder-caches",
        "Qoder caches",
        Ai,
        paths(
            &format!("{}/Qoder", support),
            &["Cache", "CachedData", "CachedExtensionVSIXs", "Code Cache", "GPUCache", "DawnGraphiteCache", "DawnWebGPUCache", "logs"],
        ),
        &["Qoder"],
    ));
    rules.push(older_than(
        7 * DAY,
        whole(
            "cursor-agent-logs",
            "Old cursor-agent logs",
            Ai,
            list(&[
                ".local/share/cursor-agent/**/*.log",
                "Library/Application Support/Cursor/User/globalStorage/anysphere.cursor-agent-worker/cursor-agent-worker-*.log",
            ]),
            &["cursor-agent", "cmdline~/bin/cursor-agent"],
        ),
    ));

    rules
}

/// The general rebuildable caches every Chromium-based app keeps in its
/// `Application Support` folder, for the apps no rule above names. Runs
/// after them, so a folder they claimed is not listed twice.
pub fn chromium_app_caches() -> Vec<JunkRule> {
    let generic = contents(
        "app-chromium-caches",
        "App web engine caches",
        JunkCategory::System,
        paths(
            "Library/Application Support/*",
            &["Code Cache", "GPUCache", "DawnCache", "GrShaderCache", "GraphiteDawnCache", "DawnGraphiteCache", "DawnWebGPUCache", "Crashpad/completed"],
        ),
        &[],
    );
    // An app's HTTP cache too, when its folder is plainly a Chromium profile.
    let http = contents(
        "app-chromium-http-caches",
        "App web caches",
        JunkCategory::System,
        paths("Library/Application Support/*", &["Cache", "CachedData"]),
        &[],
    );
    vec![filtered(Filter::ChromiumAppFolder, generic), filtered(Filter::ChromiumAppFolder, http)]
}
