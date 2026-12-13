use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    Control,
    AndroidBridge,
    ApprovalHook,
}

fn entry(args: &[String]) -> (Entry, &[String]) {
    let program = args.first().and_then(|arg| Path::new(arg).file_name());
    let args = args.get(1..).unwrap_or_default();
    // A transitional symlink or copy may retain an old executable name. The
    // release still contains only agent-screen; aliases need no second build.
    match program.and_then(|name| name.to_str()) {
        Some("agent-screen-android") => return (Entry::AndroidBridge, args),
        Some("agent-screen-approval-hook") => return (Entry::ApprovalHook, args),
        _ => (),
    }
    match args.first().map(String::as_str) {
        Some("android-bridge") => (Entry::AndroidBridge, &args[1..]),
        Some("approval-hook") => (Entry::ApprovalHook, &args[1..]),
        _ => (Entry::Control, args),
    }
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let (entry, args) = entry(&args);
    let result = match entry {
        Entry::Control => agent_screen::control::main(),
        Entry::AndroidBridge => agent_screen::android::run(args.iter().cloned()),
        Entry::ApprovalHook => {
            // Never send generic CLI output to Claude's permission protocol.
            // Failure means a silent exit and the native prompt takes over.
            agent_screen::approvals::hook_main(args.iter().cloned());
            return;
        }
    };
    if let Err(error) = result {
        let error = serde_json::json!({"ok":false,"error":error.to_string()});
        match entry {
            Entry::Control => println!("{error}"),
            Entry::AndroidBridge => eprintln!("{error}"),
            Entry::ApprovalHook => unreachable!(),
        }
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(argv: &[&str], expected: Entry, remaining: &[&str]) {
        let argv: Vec<_> = argv.iter().map(|arg| arg.to_string()).collect();
        let (actual, args) = entry(&argv);
        assert_eq!(actual, expected);
        assert_eq!(args, remaining);
    }

    #[test]
    fn unified_commands_strip_only_their_command_name() {
        check(
            &[
                "/app/agent-screen",
                "android-bridge",
                "--bind",
                "127.0.0.1:18404",
            ],
            Entry::AndroidBridge,
            &["--bind", "127.0.0.1:18404"],
        );
        check(
            &["agent-screen", "approval-hook", "--root", "/tmp/isolated"],
            Entry::ApprovalHook,
            &["--root", "/tmp/isolated"],
        );
    }

    #[test]
    fn old_executable_names_dispatch_without_consuming_options() {
        check(
            &["/app/agent-screen-android", "--root", "/tmp/isolated"],
            Entry::AndroidBridge,
            &["--root", "/tmp/isolated"],
        );
        check(
            &["/app/agent-screen-approval-hook", "--root", "/tmp/isolated"],
            Entry::ApprovalHook,
            &["--root", "/tmp/isolated"],
        );
    }

    #[test]
    fn existing_commands_and_default_stay_with_control() {
        check(&["agent-screen"], Entry::Control, &[]);
        check(
            &["agent-screen", "run", "smalltv"],
            Entry::Control,
            &["run", "smalltv"],
        );
        check(&["agent-screen", "set"], Entry::Control, &["set"]);
        check(&["agent-screen", "unknown"], Entry::Control, &["unknown"]);
    }
}
