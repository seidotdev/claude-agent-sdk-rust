use super::*;
use chrono::{Duration, TimeZone, Utc};
use serde_json::json;

/// The UTC timestamp of `hour`:00 local time `days_ago` days back, plus `ms`.
fn at(days_ago: i64, hour: u32, ms: i64) -> String {
    let date = Local::now().date_naive() - Duration::days(days_ago);
    let local = Local
        .from_local_datetime(&date.and_hms_opt(hour, 0, 0).unwrap())
        .earliest()
        .unwrap();
    (local + Duration::milliseconds(ms))
        .with_timezone(&Utc)
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

fn day(days_ago: i64) -> String {
    (Local::now().date_naive() - Duration::days(days_ago))
        .format("%Y-%m-%d")
        .to_string()
}

fn tokens(input: f64, output: f64, read: f64, created: f64) -> UsageStatsTokens {
    UsageStatsTokens {
        input_tokens: input,
        output_tokens: output,
        cache_read_input_tokens: read,
        cache_creation_input_tokens: created,
    }
}

fn write(path: &Path, lines: &[Value]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let text: Vec<String> = lines.iter().map(Value::to_string).collect();
    fs::write(path, text.join("\n") + "\nnot json").unwrap();
}

/// Two sessions (yesterday at 12:00, today at 10:00) and an agent transcript.
fn config() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("usage-stats-{}", uuid::Uuid::new_v4()));
    let project = dir.join("projects").join("p1");
    let reply = |uuid: &str, ms: i64, id: &str, model: &str, usage: Value| {
        json!({"type": "assistant", "uuid": uuid, "timestamp": at(0, 10, ms),
               "message": {"id": id, "model": model, "usage": usage,
                           "content": [{"type": "tool_use"}, {"type": "text"}]}})
    };
    write(
        &project.join("s1.jsonl"),
        &[
            json!({"type": "user", "uuid": "u1", "timestamp": at(0, 10, 0)}),
            reply(
                "a1",
                60_000,
                "msg_1",
                "m",
                json!({"input_tokens": 10, "output_tokens": 5}),
            ),
            // The same response streamed further: only 2 more output tokens.
            reply(
                "a2",
                120_000,
                "msg_1",
                "m",
                json!({"input_tokens": 10, "output_tokens": 7}),
            ),
            // A sidechain row of a main transcript is left out.
            json!({"type": "assistant", "uuid": "a3", "timestamp": at(0, 10, 180_000),
                   "isSidechain": true, "message": {"id": "msg_9", "model": "m",
                                                    "usage": {"input_tokens": 100}}}),
            // Counts as a message, never as a model.
            json!({"type": "assistant", "uuid": "a4", "timestamp": at(0, 10, 240_000),
                   "message": {"id": "msg_2", "model": "<synthetic>",
                               "usage": {"input_tokens": 50}}}),
            json!({"type": "progress", "uuid": "p1", "timestamp": at(0, 10, 300_000)}),
        ],
    );
    write(
        &project.join("s2.jsonl"),
        &[
            json!({"type": "user", "uuid": "c1", "timestamp": at(1, 12, 0),
                   "entrypoint": "sdk-ts"}),
            // No message id: the row's uuid counts the response once.
            json!({"type": "assistant", "uuid": "c2", "timestamp": at(1, 12, 1_000),
                   "message": {"model": "n", "usage": {"output_tokens": 3}}}),
        ],
    );
    // An agent's rows add tool calls and tokens, but no session or message.
    write(
        &project.join("s1").join("subagents").join("agent-x.jsonl"),
        &[
            json!({"type": "assistant", "uuid": "b1", "timestamp": at(0, 10, 30_000),
                 "isSidechain": true,
                 "message": {"id": "msg_3", "model": "m",
                             "usage": {"input_tokens": 1, "cache_read_input_tokens": 4},
                             "content": [{"type": "tool_use"}, {"type": "tool_use"}]}}),
        ],
    );
    dir
}

fn activity(date: String, messages: f64, sessions: f64, tools: f64) -> DailyActivity {
    DailyActivity {
        date,
        message_count: messages,
        session_count: sessions,
        tool_call_count: tools,
    }
}

fn model_tokens(date: String, by_model: &[(&str, f64)]) -> DailyModelTokens {
    DailyModelTokens {
        date,
        tokens_by_model: by_model.iter().map(|(m, n)| (m.to_string(), *n)).collect(),
    }
}

#[test]
fn counts_transcripts_without_saved_totals() {
    let dir = config();
    let options = UsageStatsOptions {
        recent: true,
        ..UsageStatsOptions::default()
    };
    let stats = read(&options, &dir).unwrap();
    let m = tokens(11.0, 7.0, 4.0, 0.0);
    let n = tokens(0.0, 3.0, 0.0, 0.0);
    let expected = UsageStats {
        total_sessions: 2.0,
        total_messages: 6.0,
        active_days: 2,
        streaks: UsageStreaks {
            current_streak: 2,
            longest_streak: 2,
        },
        daily_activity: vec![
            activity(day(1), 2.0, 1.0, 0.0),
            activity(day(0), 4.0, 1.0, 4.0),
        ],
        daily_model_tokens: vec![
            model_tokens(day(1), &[("n", 3.0)]),
            model_tokens(day(0), &[("m", 22.0)]),
        ],
        longest_session: Some(LongestSession {
            duration: 240_000.0,
        }),
        model_usage: [("m".to_string(), m), ("n".to_string(), n)].into(),
        // Hours 10 and 12 tie; the earlier wins.
        peak_activity_hour: Some(10),
        recent: Some(RecentUsage {
            from_date: day(29),
            days: vec![
                RecentDay {
                    date: day(1),
                    usage_by_model: [("n".to_string(), n)].into(),
                    longest_session_ms: Some(1_000.0),
                },
                RecentDay {
                    date: day(0),
                    usage_by_model: [("m".to_string(), m)].into(),
                    longest_session_ms: Some(240_000.0),
                },
            ],
        }),
    };
    assert_eq!(stats, expected);

    let options = UsageStatsOptions {
        entrypoint: Some("sdk-ts".into()),
        ..UsageStatsOptions::default()
    };
    let only = read(&options, &dir).unwrap();
    assert_eq!((only.total_sessions, only.total_messages), (1.0, 1.0));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn adds_a_scan_to_saved_totals() {
    let dir = config();
    // Counted up to UTC midnight after 3 days ago, so both sessions are new.
    let cache = json!({
        "version": 5, "lastComputedDate": day(3), "dailyModelTokensVersion": 6,
        "dailyActivity": [{"date": day(3), "messageCount": 5, "sessionCount": 1,
                           "toolCallCount": 1}],
        "dailyModelTokens": [{"date": day(3), "tokensByModel": {"m": 100}}],
        "modelUsage": {"m": {"inputTokens": 60, "outputTokens": 40}},
        "totalSessions": 1, "totalMessages": 5, "longestSession": {"duration": 999_999},
        "hourCounts": {"12": 3}
    });
    fs::write(dir.join("stats-cache.json"), cache.to_string()).unwrap();
    let stats = read(&UsageStatsOptions::default(), &dir).unwrap();
    let expected = UsageStats {
        total_sessions: 3.0,
        total_messages: 11.0,
        active_days: 3,
        streaks: UsageStreaks {
            current_streak: 2,
            longest_streak: 2,
        },
        daily_activity: vec![
            activity(day(3), 5.0, 1.0, 1.0),
            activity(day(1), 2.0, 1.0, 0.0),
            activity(day(0), 4.0, 1.0, 4.0),
        ],
        daily_model_tokens: vec![
            model_tokens(day(3), &[("m", 100.0)]),
            model_tokens(day(1), &[("n", 3.0)]),
            model_tokens(day(0), &[("m", 22.0)]),
        ],
        longest_session: Some(LongestSession {
            duration: 999_999.0,
        }),
        model_usage: [
            ("m".to_string(), tokens(71.0, 47.0, 4.0, 0.0)),
            ("n".to_string(), tokens(0.0, 3.0, 0.0, 0.0)),
        ]
        .into(),
        peak_activity_hour: Some(12),
        recent: None,
    };
    assert_eq!(stats, expected);
    fs::remove_dir_all(dir).unwrap();
}
