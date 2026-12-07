//! Sends open to-dos to a Discord webhook on demand.
use crate::{Error, todo::Todo};
use serde::Serialize;
use serde_json::json;
use std::{env, fmt::Write as _, time::Duration};

const DISCORD_CONTENT_LIMIT: usize = 2000;
const INVALID_WEBHOOK: &str =
    "DISCORD_WEBHOOK_URL must be an http(s) URL or discord://<token>@<id>";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum NotifyOutcome {
    Sent { count: usize },
    Empty { count: usize },
    Unconfigured { count: usize },
}

pub fn webhook_url_from_env() -> Result<Option<String>, Error> {
    match env::var("DISCORD_WEBHOOK_URL") {
        Ok(value) => parse_webhook_url(Some(&value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(Error::Invalid(
            "DISCORD_WEBHOOK_URL must be valid UTF-8".into(),
        )),
    }
}

pub fn parse_webhook_url(raw: Option<&str>) -> Result<Option<String>, Error> {
    let Some(value) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(Error::Invalid(INVALID_WEBHOOK.into()));
    }
    if let Some(rest) = value.strip_prefix("discord://") {
        let Some((token, id)) = rest.split_once('@') else {
            return Err(Error::Invalid(INVALID_WEBHOOK.into()));
        };
        let valid_token = !token.is_empty() && !token.contains(['/', '@', '?', '#']);
        let valid_id = !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
        if !valid_token || !valid_id {
            return Err(Error::Invalid(INVALID_WEBHOOK.into()));
        }
        return Ok(Some(format!(
            "https://discord.com/api/webhooks/{id}/{token}"
        )));
    }
    let lower = value.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"));
    if rest.is_some_and(|host| !host.is_empty() && !host.starts_with('/')) {
        Ok(Some(value.to_owned()))
    } else {
        Err(Error::Invalid(INVALID_WEBHOOK.into()))
    }
}

fn format_line(todo: &Todo) -> String {
    let mut line = format!("- {}", todo.meta.title);
    if let Some(due) = &todo.meta.due {
        let _ = write!(line, "（期限: {due}）");
    }
    if let Some(url) = &todo.meta.url {
        let _ = write!(line, " <{url}>");
    }
    line
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    if max_chars == 0 {
        return String::new();
    }
    let mut out: String = text.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

#[must_use]
pub fn format_open_todos(todos: &[Todo]) -> Option<String> {
    if todos.is_empty() {
        return None;
    }
    let mut out = format!("未完了のToDo（{}件）", todos.len());
    let mut out_chars = out.chars().count();
    for (index, todo) in todos.iter().enumerate() {
        let line = format_line(todo);
        let line_chars = line.chars().count();
        let remaining_after = todos.len() - index - 1;
        let trailer_reserve = if remaining_after > 0 {
            format!("\n…ほか {remaining_after} 件").chars().count()
        } else {
            0
        };
        if out_chars + 1 + line_chars + trailer_reserve <= DISCORD_CONTENT_LIMIT {
            out.push('\n');
            out.push_str(&line);
            out_chars += 1 + line_chars;
            continue;
        }
        if index == 0 {
            let trailer = if remaining_after > 0 {
                format!("\n…ほか {remaining_after} 件")
            } else {
                String::new()
            };
            let room =
                DISCORD_CONTENT_LIMIT.saturating_sub(out_chars + 1 + trailer.chars().count());
            out.push('\n');
            out.push_str(&truncate_chars(&line, room));
            out.push_str(&trailer);
            return Some(out);
        }
        let omitted = todos.len() - index;
        let _ = write!(out, "\n…ほか {omitted} 件");
        return Some(out);
    }
    Some(out)
}

#[derive(Clone)]
pub struct Notifier {
    webhook_url: Option<String>,
    client: reqwest::Client,
}

impl Notifier {
    #[must_use]
    pub fn new(webhook_url: Option<String>) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .expect("HTTP client builds");
        Self {
            webhook_url,
            client,
        }
    }

    #[must_use]
    pub fn disabled() -> Self {
        Self::new(None)
    }

    #[must_use]
    pub fn is_configured(&self) -> bool {
        self.webhook_url.is_some()
    }

    pub async fn send_open_todos(&self, todos: &[Todo]) -> Result<NotifyOutcome, Error> {
        let Some(url) = &self.webhook_url else {
            return Ok(NotifyOutcome::Unconfigured { count: todos.len() });
        };
        let Some(content) = format_open_todos(todos) else {
            return Ok(NotifyOutcome::Empty { count: 0 });
        };
        let response = self
            .client
            .post(url)
            .json(&json!({ "content": content }))
            .send()
            .await
            .map_err(|e| {
                Error::Notify(format!(
                    "discord webhook request failed: {}",
                    e.without_url()
                ))
            })?;
        if !response.status().is_success() {
            return Err(Error::Notify(format!(
                "discord webhook returned HTTP {}",
                response.status().as_u16()
            )));
        }
        Ok(NotifyOutcome::Sent { count: todos.len() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::todo::Meta;
    use serde_json::Map;

    fn open_todo(id: &str, title: &str, due: Option<&str>, url: Option<&str>) -> Todo {
        Todo {
            id: id.into(),
            meta: Meta {
                title: title.into(),
                url: url.map(Into::into),
                due: due.map(Into::into),
                source: None,
                external_key: None,
                created_at: "2026-01-01T00:00:00Z".into(),
                updated_at: "2026-01-01T00:00:00Z".into(),
                done_at: None,
                extra: Map::new(),
            },
            body: String::new(),
        }
    }

    #[test]
    fn webhook_url_accepts_empty_http_https_and_shoutrrr_discord() {
        assert_eq!(
            parse_webhook_url(None).expect("none is valid"),
            None,
            "absent value disables notifications"
        );
        assert_eq!(
            parse_webhook_url(Some("")).expect("empty is valid"),
            None,
            "empty string disables notifications"
        );
        assert_eq!(
            parse_webhook_url(Some("   ")).expect("whitespace is valid"),
            None,
            "blank string disables notifications"
        );
        assert_eq!(
            parse_webhook_url(Some("https://discord.com/api/webhooks/123/abc"))
                .expect("https webhook is valid"),
            Some("https://discord.com/api/webhooks/123/abc".into()),
            "https webhook passes through"
        );
        assert_eq!(
            parse_webhook_url(Some("  http://127.0.0.1:9999/hook  "))
                .expect("http webhook is valid"),
            Some("http://127.0.0.1:9999/hook".into()),
            "http webhook trims whitespace"
        );
        assert_eq!(
            parse_webhook_url(Some("discord://secret-token@123456789"))
                .expect("shoutrrr discord url is valid"),
            Some("https://discord.com/api/webhooks/123456789/secret-token".into()),
            "shoutrrr discord url converts to webhook endpoint"
        );
    }

    #[test]
    fn webhook_url_rejects_malformed_values() {
        for raw in [
            "ftp://example.com/hook",
            "https://",
            "https://example.com/has space",
            "discord://missing-at",
            "discord://@12345",
            "discord://token@",
            "discord://token@not-digits",
            "discord://bad/token@12345",
        ] {
            assert!(
                parse_webhook_url(Some(raw)).is_err(),
                "expected invalid webhook url: {raw}"
            );
        }
    }

    #[test]
    fn format_open_todos_returns_none_when_empty() {
        assert_eq!(
            format_open_todos(&[]),
            None,
            "empty list should produce no message"
        );
    }

    #[test]
    fn format_open_todos_lists_title_due_and_angle_bracketed_url() {
        let todos = vec![
            open_todo(
                "1",
                "申請書を出す",
                Some("2026-12-10"),
                Some("https://example.com/form"),
            ),
            open_todo("2", "牛乳を買う", None, None),
        ];
        let text = format_open_todos(&todos).expect("non-empty list formats");
        assert_eq!(
            text,
            "未完了のToDo（2件）\n- 申請書を出す（期限: 2026-12-10） <https://example.com/form>\n- 牛乳を買う",
            "formatted digest should match expected plain text"
        );
    }

    #[test]
    fn format_open_todos_truncates_within_discord_2000_char_limit() {
        let todos: Vec<_> = (1..=60)
            .map(|i| {
                open_todo(
                    &i.to_string(),
                    &format!("項目{i}: {}", "あ".repeat(40)),
                    Some("2026-12-31"),
                    None,
                )
            })
            .collect();
        let text = format_open_todos(&todos).expect("long list formats");
        assert!(
            text.chars().count() <= 2000,
            "length {} exceeds 2000",
            text.chars().count()
        );
        assert!(text.contains("…ほか"), "expected truncation note: {text}");
    }
}
