//! Finds the crash report a game left behind, so the launcher can show a short cause
//! instead of a bare exit code.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

/// Reports older than this belong to an earlier run.
const RECENT: Duration = Duration::from_secs(10 * 60);

/// Returns a one line cause and the report it came from, from the newest
/// `crash-reports/*.txt` or JVM `hs_err_pid*.log` written in the last few minutes.
pub fn find_recent(dot_minecraft: &Path) -> (Option<Arc<str>>, Option<Arc<Path>>) {
    let mut candidates = Vec::new();
    collect(&dot_minecraft.join("crash-reports"), |name| name.ends_with(".txt"), &mut candidates);
    collect(dot_minecraft, |name| name.starts_with("hs_err_pid") && name.ends_with(".log"), &mut candidates);

    let Some((path, _)) = candidates.into_iter().max_by_key(|(_, modified)| *modified) else {
        return (None, None);
    };

    let reason = std::fs::read(&path).ok().and_then(|bytes| {
        let text = String::from_utf8_lossy(&bytes[..bytes.len().min(64 * 1024)]).into_owned();
        summarize(&text)
    });
    (reason.map(Arc::from), Some(Arc::from(path.as_path())))
}

fn collect(dir: &Path, matches: impl Fn(&str) -> bool, out: &mut Vec<(PathBuf, SystemTime)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !matches(name) {
            continue;
        }
        let Ok(modified) = entry.metadata().and_then(|m| m.modified()) else { continue };
        if now.duration_since(modified).is_ok_and(|age| age <= RECENT) {
            out.push((entry.path(), modified));
        }
    }
}

/// Picks the most useful line: the exception under "Description:" in a Minecraft report,
/// or the problematic frame in a JVM error log.
fn summarize(text: &str) -> Option<String> {
    let mut lines = text.lines().map(str::trim);
    if text.contains("---- Minecraft Crash Report ----") {
        let mut description = None;
        while let Some(line) = lines.next() {
            if let Some(rest) = line.strip_prefix("Description:") {
                description = Some(rest.trim().to_string());
                break;
            }
        }
        let exception = lines.find(|line| !line.is_empty()).map(|line| shorten_exception(line));
        return match (description, exception) {
            (Some(d), Some(e)) => Some(format!("{d}: {e}")),
            (d, e) => d.or(e),
        };
    }
    if text.contains("A fatal error has been detected by the Java Runtime Environment") {
        let frame = text.lines().find_map(|line| line.trim().strip_prefix("# Problematic frame:").map(|_| ()));
        let detail = text.lines().skip_while(|l| !l.contains("# Problematic frame:")).nth(1)
            .map(|l| l.trim_start_matches('#').trim().to_string());
        return Some(match (frame, detail) {
            (Some(()), Some(detail)) if !detail.is_empty() => format!("Java crashed in {detail}"),
            _ => "Java crashed".to_string(),
        });
    }
    None
}

/// `java.lang.IllegalStateException: Foo` becomes `IllegalStateException: Foo`.
fn shorten_exception(line: &str) -> String {
    let (class, message) = line.split_once(':').unwrap_or((line, ""));
    let short = class.rsplit('.').next().unwrap_or(class);
    let message = message.trim();
    let mut out = if message.is_empty() { short.to_string() } else { format!("{short}: {message}") };
    if out.chars().count() > 160 {
        out = out.chars().take(157).collect::<String>() + "...";
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minecraft_report() {
        let text = "---- Minecraft Crash Report ----\n// Oops\n\nTime: now\nDescription: Mod loading error has occurred\n\njava.lang.RuntimeException: Mixin apply failed\n\tat foo";
        assert_eq!(summarize(text).as_deref(), Some("Mod loading error has occurred: RuntimeException: Mixin apply failed"));
    }

    #[test]
    fn jvm_report() {
        let text = "#\n# A fatal error has been detected by the Java Runtime Environment:\n# Problematic frame:\n# C  [atio6axx.dll+0x1234]\n";
        assert_eq!(summarize(text).as_deref(), Some("Java crashed in C  [atio6axx.dll+0x1234]"));
    }
}
