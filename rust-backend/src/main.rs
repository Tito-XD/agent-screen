fn main() {
    if let Err(error) = agent_screen::control::main() {
        println!(
            "{}",
            serde_json::json!({"ok":false,"error":error.to_string()})
        );
        std::process::exit(1);
    }
}
