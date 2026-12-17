use sei_claude_agent_sdk::internal::parser::parse_message_line;
use sei_claude_agent_sdk::Message;

fn main() {
    let path = std::env::args().nth(1).expect("path to jsonl");
    for (idx, line) in std::fs::read_to_string(path).unwrap().lines().enumerate() {
        match parse_message_line(line) {
            Ok(Message::Unknown(_)) => println!("{idx}: unknown type"),
            Ok(_) => println!("{idx}: ok"),
            Err(err) => println!("{idx}: ERROR {err}"),
        }
    }
}
