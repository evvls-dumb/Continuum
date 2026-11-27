mod common;

use std::collections::BTreeMap;

use common::{Mcp, select, shell};
use serde_json::json;

#[tokio::test]
async fn real_pty_isolation_with_sixteen_sessions_and_eviction() {
    let mut client = Mcp::start(&["--history-bytes", "4096"]).await;
    let mut requests = BTreeMap::new();
    for index in 0..16 {
        let request = client.begin("tools/call", json!({"name":"terminal_create","arguments":{"shell":shell(),"name":format!("worker-{index}")}})).await;
        requests.insert(request, index);
    }
    let mut created = Vec::new();
    for _ in 0..16 {
        let reply = client.response().await;
        let index = requests.remove(&reply["id"].as_u64().unwrap()).unwrap();
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        created.push((index, reply["result"]["structuredContent"].clone()));
    }
    let mut sessions = Vec::new();
    for (index, result) in created {
        sessions.push((index, client.wait_for_ready(result).await));
    }
    assert_eq!(
        client.command(&sessions[0].1, "echo STRESS_READY").await["command_state"],
        "completed"
    );
    for (index, id) in &sessions {
        let line = format!("WORKER_{index:02}_OUTPUT benchmark payload");
        let command = select(
            "i=0; while [ $i -lt 240 ]; do printf '%s\\n' 'LINE'; i=$((i+1)); done",
            "1..240 | ForEach-Object { [Console]::WriteLine('LINE') }",
        )
        .replace("LINE", &line);
        let req = client.begin("tools/call", json!({"name":"terminal_execute","arguments":{"id":id,"command":command,"wait_ms":5000}})).await;
        requests.insert(req, *index);
    }
    let mut commands = Vec::new();
    for _ in 0..16 {
        let response = client.response().await;
        let index = requests.remove(&response["id"].as_u64().unwrap()).unwrap();
        assert_eq!(response["result"]["isError"], false, "{response}");
        commands.push((index, response["result"]["structuredContent"].clone()));
    }
    for (index, result) in commands {
        let id = result["id"].as_str().unwrap().to_owned();
        let status = client.wait_for_completion(&id, result).await;
        assert_eq!(status["command_state"], "completed", "{status}");
        let text = status["output"].as_str().unwrap();
        assert!(text.contains(&format!("WORKER_{index:02}_OUTPUT")));
        assert!(
            sessions.iter().all(|(other, _)| *other == index
                || !text.contains(&format!("WORKER_{other:02}_OUTPUT")))
        );
        assert_eq!(status["history_gap"], true, "{status}");
    }
    let (_, first) = &sessions[0];
    let output = client
        .ok(
            "terminal_check",
            json!({"id":first,"cursor":"0","format":"raw","max_bytes":512}),
        )
        .await;
    assert_eq!(output["history_gap"], true);
    assert_eq!(output["truncated"], true);
    assert_eq!(output["output"].as_str().unwrap().len(), 684);
    let running = client.ok("terminal_execute", json!({
        "id":first,
        "command":select("while :; do printf 'running\\n'; done", "while ($true) { [Console]::WriteLine('running') }")
    })).await;
    assert!(matches!(
        running["command_state"].as_str(),
        Some("submitted" | "running")
    ));
    let closed = client
        .ok("terminal_close", json!({"id":first,"force":true}))
        .await;
    assert_eq!(closed["shell_reaped"], true);
    if cfg!(windows) {
        assert_eq!(closed["process_tree"], "job_empty");
    }
    client
        .create(json!({"shell":shell(),"name":"capacity-reused"}))
        .await;
    client.finish().await;
}
