use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::thread;
use tempfile::TempDir;

const ID: &str = "11111111-2222-4333-8444-555555555555";

struct Fixture {
    home: TempDir,
    main: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let project = home.path().join("projects").join("A-project");
        let agents = project.join(ID).join("subagents");
        fs::create_dir_all(&agents).unwrap();
        let main = project.join(format!("{ID}.jsonl"));
        let first = row("user", "a", json!("First decision"));
        let mut hidden = row("user", "d", json!("hidden summary"));
        hidden["isCompactSummary"] = true.into();
        let mut side = row("assistant", "e", json!("hidden sidechain"));
        side["isSidechain"] = true.into();
        let rows = [
            json!({"type": "custom-title", "customTitle": "Working on a prototype"}),
            first.clone(),
            first,
            row(
                "assistant",
                "b",
                json!([
                    {"type": "thinking", "thinking": "hidden reasoning"},
                    {"type": "text", "text": "Keep 😀 in UTF-8"}
                ]),
            ),
            row(
                "user",
                "c",
                json!([{"type": "tool_result", "content": "hidden result"}]),
            ),
            hidden,
            side,
            row("user", "f", json!("Second decision")),
            row("assistant", "g", json!("Final reply")),
        ];
        let lines = rows
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\r\n");
        fs::write(&main, format!("{lines}\r\n{{\"truncated\"")).unwrap();
        let mut child = row("assistant", "h", json!("Worker decision"));
        child["isSidechain"] = true.into();
        fs::write(agents.join("agent-worker.jsonl"), child.to_string()).unwrap();
        Self { home, main }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_claude-chats"))
            .arg("--home")
            .arg(self.home.path())
            .args(args)
            .output()
            .unwrap()
    }

    fn text(&self, args: &[&str]) -> String {
        let result = self.run(args);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    }
}

fn row(role: &str, id: &str, content: Value) -> Value {
    json!({"type": role, "uuid": id, "message": {"content": content}, "cwd": "C:/Projects/A project"})
}

#[test]
fn lists_searches_and_pages_dialogue() {
    let fixture = Fixture::new();
    assert!(
        fixture
            .text(&[
                "list",
                "--tree",
                "--project",
                "a PROJECT",
                "--search",
                "prototype"
            ])
            .contains("agent-worker")
    );
    assert!(fixture.text(&["list", "--project", "absent"]).is_empty());
    let files = fixture.text(&["files", ID]);
    assert_eq!(files.lines().next(), fixture.main.to_str());
    assert!(
        files
            .lines()
            .nth(1)
            .unwrap()
            .ends_with("agent-worker.jsonl")
    );
    assert!(
        fixture
            .text(&["stats", "1111"])
            .contains("Messages: 2 user, 2 assistant")
    );
    let all = fixture.text(&["read", ID]);
    assert!(!all.contains("hidden"));
    assert!(
        fixture
            .text(&["read", ID, "--turns", "1"])
            .contains("First decision")
    );
    assert!(
        !fixture
            .text(&["read", ID, "--tail", "1"])
            .contains("First decision")
    );
    assert!(
        !fixture
            .text(&["read", ID, "--users"])
            .contains("Final reply")
    );
    assert!(
        fixture
            .text(&["read", ID, "--agent", "agent-worker"])
            .contains("Worker decision")
    );
    assert!(
        fixture
            .text(&["grep", "decision", "--agents"])
            .contains("Worker decision")
    );
    let emoji = all.find('😀').unwrap();
    let result = fixture.run(&["read", ID, "--max", &(emoji + 2).to_string()]);
    assert!(result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains(&format!("--offset {emoji}")));
    assert_eq!(
        String::from_utf8(result.stdout).unwrap()
            + &fixture.text(&["read", ID, "--offset", &emoji.to_string()]),
        all
    );
}

fn ollama(responses: Vec<Value>) -> (String, thread::JoinHandle<Vec<(String, Value)>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        responses.into_iter().map(|response| {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let route = line.split_whitespace().nth(1).unwrap().to_string();
            let mut length = 0;
            loop {
                line.clear();
                reader.read_line(&mut line).unwrap();
                if line.trim().is_empty() { break; }
                if let Some(size) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = size.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let response = response.to_string();
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).unwrap();
            (route, serde_json::from_slice(&body).unwrap())
        }).collect()
    });
    (endpoint, worker)
}

#[test]
fn briefs_use_bounded_utf8_and_validate_turns_and_model() {
    let fixture = Fixture::new();
    let model = json!({"details": {"parameter_size": "4B", "quantization_level": "Q4_K_M"}});
    let summary = |turn| {
        json!({"message": {"content": json!({
        "Decisions": [{"text": "Keep the decision.", "turns": [turn]}],
        "Files mentioned": [], "Unresolved issues": [], "Next steps": []
    }).to_string()}})
    };
    let args = |url: &str, flags: &[&str]| {
        let mut args = vec!["brief", ID, "--model", "test-model", "--endpoint", url];
        args.extend_from_slice(flags);
        fixture.run(&args)
    };
    let (url, worker) = ollama(vec![model.clone(), summary(2)]);
    let output = args(&url, &["--tail", "1"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let output = String::from_utf8(output.stdout).unwrap();
    assert!(output.contains("Based on T2–T2."));
    assert!(output.contains("Keep the decision. (T2)"));
    let calls = worker.join().unwrap();
    assert_eq!(calls[0].0, "/api/show");
    assert_eq!(calls[1].0, "/api/chat");
    let input = calls[1].1["messages"][1]["content"].as_str().unwrap();
    assert!(input.contains("Second decision"));
    assert!(!input.contains("First decision"));

    let (url, worker) = ollama(vec![model.clone(), summary(2)]);
    let output = args(&url, &[]);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("Based on T1–T2."));
    worker.join().unwrap();

    fs::write(
        &fixture.main,
        row(
            "user",
            "x",
            json!(format!("Early {} Latest", "😀".repeat(5000))),
        )
        .to_string(),
    )
    .unwrap();
    let (url, worker) = ollama(vec![model.clone(), summary(1)]);
    let output = args(&url, &[]);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("size-limited excerpt"));
    let calls = worker.join().unwrap();
    let input = calls[1].1["messages"][1]["content"].as_str().unwrap();
    assert!(input.len() <= 12_000 && input.contains("Latest"));
    assert!(!input.contains("Early 😀") && !input.contains('\u{fffd}'));

    let (url, worker) = ollama(vec![model.clone(), summary(99)]);
    let result = args(&url, &[]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("invalid turn citations"));
    worker.join().unwrap();

    let mut hosted = model;
    hosted["remote_model"] = "hosted".into();
    let (url, worker) = ollama(vec![hosted]);
    let result = args(&url, &[]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("local weights"));
    assert_eq!(worker.join().unwrap()[0].0, "/api/show");
    let result = args("https://example.com", &[]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("loopback HTTP origin"));
}
