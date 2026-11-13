use crate::process_runner;
use std::time::Duration;

pub fn pending_system_updates() -> Vec<String> {
    let result = process_runner::run(
        "/usr/sbin/softwareupdate",
        &["-l".to_string()],
        Duration::from_secs(120),
    );
    if result.timed_out {
        return vec!["Timed out while querying softwareupdate.".to_string()];
    }
    if result.status != 0 {
        let message = result.stderr.trim();
        return vec![if message.is_empty() {
            format!("softwareupdate exited {}", result.status)
        } else {
            message.to_string()
        }];
    }

    let mut updates: Vec<String> = Vec::new();
    let mut current_label: Option<String> = None;

    for raw_line in result.stdout.split('\n') {
        let line = raw_line.trim();
        if let Some(label) = line.strip_prefix("* Label:") {
            current_label = Some(label.trim().to_string());
        } else if let Some(title) = line.strip_prefix("Title:") {
            match &current_label {
                Some(label) => updates.push(format!("{} — {}", label, title.trim())),
                None => updates.push(line.to_string()),
            }
        }
    }

    if updates.is_empty() {
        vec!["No system updates available.".to_string()]
    } else {
        updates
    }
}
