//! `pockymoe plane`: the operation it sends and what it prints.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;

/// Answer one /api/cli request with `answer`; return the request body.
fn serve_once(answer: &'static str) -> (String, std::thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let worker = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = stream.read(&mut buf).unwrap();
            request.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&request).to_string();
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let length = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length: ")
                            .map(|v| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if body.len() >= length {
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                        answer.len()
                    );
                    stream.write_all(reply.as_bytes()).unwrap();
                    return body.to_string();
                }
            }
        }
    });
    (url, worker)
}

fn run(url: &str, args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_pockymoe"))
        .env_clear()
        .args(["--url", url, "--token", "fixture"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn query_prints_the_text_and_json_prints_the_structure() {
    let answer = r#"{"text":"Plane work items (header)\nCLOUD-1 | Crash | Todo (unstarted) | — | Bug | —\n-- 1 matching item","items":[{"identifier":"CLOUD-1"}],"total":1}"#;
    let (url, worker) = serve_once(answer);
    let out = run(
        &url,
        &["plane", "query", "--project", "CLOUD", "--label", "Bug"],
    );
    assert!(out.contains("CLOUD-1 | Crash | Todo (unstarted)"), "{out}");
    let body: serde_json::Value = serde_json::from_str(&worker.join().unwrap()).unwrap();
    assert_eq!(body["operation"], "planeQuery");
    assert_eq!(body["projects"][0], "CLOUD");
    assert_eq!(body["labels"]["any"][0], "Bug");

    let (url, worker) = serve_once(answer);
    let out = run(&url, &["plane", "show", "cloud-1", "--json"]);
    let printed: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert!(printed.get("text").is_none(), "{out}");
    assert_eq!(printed["items"][0]["identifier"], "CLOUD-1");
    let body: serde_json::Value = serde_json::from_str(&worker.join().unwrap()).unwrap();
    assert_eq!(body["operation"], "planeShow");
    assert_eq!(body["identifier"], "cloud-1");
}

#[test]
fn create_sends_the_description_file_and_prints_the_link() {
    let answer = r#"{"text":"Created CLOUD-47: https://plane.example.com/acme/browse/CLOUD-47/","identifier":"CLOUD-47","url":"https://plane.example.com/acme/browse/CLOUD-47/","externalId":"T012:C034:1764800000.123456"}"#;
    let dir = std::env::temp_dir().join(format!("pockymoe-plane-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("report.md");
    std::fs::write(&file, "Steps:\n- open\n- crash").unwrap();
    let (url, worker) = serve_once(answer);
    let out = run(
        &url,
        &[
            "plane",
            "create",
            "--project",
            "CLOUD",
            "--title",
            "Login fails",
            "--description-file",
            file.to_str().unwrap(),
            "--label",
            "Bug",
            "--slack-ref",
            "slack:T012:C034:1764800000.123456",
        ],
    );
    assert_eq!(
        out.trim(),
        "Created CLOUD-47: https://plane.example.com/acme/browse/CLOUD-47/"
    );
    let body: serde_json::Value = serde_json::from_str(&worker.join().unwrap()).unwrap();
    assert_eq!(body["operation"], "planeCreate");
    assert_eq!(body["description"], "Steps:\n- open\n- crash");
    assert_eq!(body["slackRef"], "slack:T012:C034:1764800000.123456");

    let (url, worker) = serve_once(answer);
    let out = run(
        &url,
        &[
            "plane",
            "comment",
            "CLOUD-47",
            "--body-file",
            file.to_str().unwrap(),
            "--json",
        ],
    );
    let printed: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(printed["identifier"], "CLOUD-47");
    let body: serde_json::Value = serde_json::from_str(&worker.join().unwrap()).unwrap();
    assert_eq!(body["operation"], "planeComment");
    assert_eq!(body["bodyFormat"], "markdown");
    let _ = std::fs::remove_dir_all(&dir);
}
