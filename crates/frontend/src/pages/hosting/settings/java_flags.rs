//! The Java arguments the hosting recommends. The same rules as on its website.

pub const COMPACT_HEADERS: &str = "-XX:+UseCompactObjectHeaders";
/// The first Java that knows [`COMPACT_HEADERS`]
pub const COMPACT_HEADERS_SINCE: u8 = 25;
const UNLOCK: &str = "-XX:+UnlockExperimentalVMOptions";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Removed,
    Same,
    Added,
}

/// Quoted parts stay together
fn split(args: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut part = String::new();
    let mut quote = None;
    for character in args.chars() {
        match quote {
            Some(open) => {
                if character == open {
                    quote = None;
                }
            },
            None if character.is_whitespace() => {
                if !part.is_empty() {
                    parts.push(std::mem::take(&mut part));
                }
                continue;
            },
            None if character == '"' || character == '\'' => quote = Some(character),
            None => {},
        }
        part.push(character);
    }
    if !part.is_empty() {
        parts.push(part);
    }
    parts
}

/// Args written one per line stay one per line
fn join(args: &[String], like: &str) -> String {
    args.join(if like.trim().contains('\n') { "\n" } else { " " })
}

/// Settings of a garbage collector, which would fight with the recommended one
fn tunes_memory(arg: &str) -> bool {
    if arg.starts_with("-Xmn") || arg.starts_with("-Dusing.aikars.flags=") || arg.starts_with("-Daikars.new.flags=") {
        return true;
    }
    let Some(flag) = arg.strip_prefix("-XX:") else { return false };
    let switch = flag.strip_prefix(['+', '-']);
    if let Some(name) = switch
        && ((name.starts_with("Use") && name.ends_with("GC"))
            || ["AlwaysPreTouch", "DisableExplicitGC", "PerfDisableSharedMem", "ExplicitGCInvokesConcurrent"].contains(&name))
    {
        return true;
    }
    if let Some((name, _)) = flag.split_once('=')
        && ["InitiatingHeapOccupancyPercent", "SurvivorRatio", "MaxTenuringThreshold", "NewRatio", "NewSize", "MaxNewSize", "TargetSurvivorRatio"]
            .contains(&name)
    {
        return true;
    }
    let name = switch.unwrap_or(flag);
    ["G1", "Shenandoah", "CMS", "ParallelGC", "ParallelRef", "Conc", "GCTime", "MaxGC", "MinHeapFree", "MaxHeapFree", "AdaptiveSize"]
        .iter().any(|start| name.starts_with(start))
        || name.strip_prefix('Z').is_some_and(|rest| rest.starts_with(|next: char| next.is_ascii_uppercase()))
}

/// An idle server then gives memory back to the system. Everything that isn't about memory stays.
pub fn recommended(current: &str, java: u8) -> String {
    let mut kept: Vec<String> = split(current).into_iter().filter(|arg| !tunes_memory(arg)).collect();
    if !kept.iter().any(|arg| arg.starts_with("-XX:") && arg != UNLOCK && arg != COMPACT_HEADERS) {
        kept.retain(|arg| arg != UNLOCK);
    }
    let mut args = vec!["-XX:+UseG1GC".to_string()];
    if java >= 12 {
        args.push("-XX:G1PeriodicGCInterval=300000".to_string());
    }
    args.extend(kept);
    join(&args, current)
}

/// What is removed comes first
pub fn compare(old: &str, new: &str) -> Vec<(Change, String)> {
    let (old, new) = (split(old), split(new));
    let mut changes: Vec<_> = old.iter().filter(|arg| !new.contains(arg)).map(|arg| (Change::Removed, arg.clone())).collect();
    changes.extend(new.into_iter().map(|arg| (if old.contains(&arg) { Change::Same } else { Change::Added }, arg)));
    changes
}

pub fn has_compact_headers(args: &str) -> bool {
    split(args).iter().any(|arg| arg == COMPACT_HEADERS)
}

pub fn with_compact_headers(args: &str, on: bool) -> String {
    let mut parts = split(args);
    parts.retain(|arg| arg != COMPACT_HEADERS);
    if on {
        parts.push(COMPACT_HEADERS.to_string());
    }
    join(&parts, args)
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn replaces_only_memory_flags() {
        let aikar = "-XX:+UseZGC -XX:+ZGenerational -XX:+UnlockExperimentalVMOptions -XX:G1NewSizePercent=30 -XX:MaxGCPauseMillis=200 \
            -XX:SurvivorRatio=32 -Dusing.aikars.flags=https://mcflags.emc.gs -Dname=\"My server\" -Dfml.readTimeout=90";
        let new = recommended(aikar, 21);
        assert_eq!(new, "-XX:+UseG1GC -XX:G1PeriodicGCInterval=300000 -Dname=\"My server\" -Dfml.readTimeout=90");
        assert_eq!(recommended(&new, 21), new);
        assert_eq!(recommended("", 8), "-XX:+UseG1GC");
        // Some other experimental option still needs the unlock
        assert_eq!(recommended("-XX:+UnlockExperimentalVMOptions\n-XX:+UseFoo", 8), "-XX:+UseG1GC\n-XX:+UnlockExperimentalVMOptions\n-XX:+UseFoo");
        assert_eq!(compare("-A -B", "-B -C"), [
            (Change::Removed, "-A".to_string()), (Change::Same, "-B".to_string()), (Change::Added, "-C".to_string()),
        ]);
        let compact = with_compact_headers("-A", true);
        assert!(has_compact_headers(&compact));
        assert_eq!(with_compact_headers(&compact, false), "-A");
    }
}
