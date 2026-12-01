pub(super) enum RequestMatch {
    None,
    Weak,
    Strong,
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub(super) fn request(mut text: &str) -> RequestMatch {
    let mut result = RequestMatch::None;
    let mut code = None;
    loop {
        let (span, rest) = text
            .split_once('`')
            .map_or((text, None), |(span, rest)| (span, Some(rest)));
        if code.is_none() {
            let pieces = span.split(|c| !word_char(c) && !matches!(c, '.' | '/' | '\\' | '-'));
            for piece in pieces {
                let piece = piece.trim_end_matches('.');
                if piece.contains(['.', '/', '\\']) {
                    continue;
                }
                for word in piece.split('-') {
                    match word.to_ascii_lowercase().as_str() {
                        "connection" | "connections" | "socket" | "sockets" | "websocket"
                        | "websockets" | "realtime" | "offline" | "token" | "tokens"
                        | "session" | "sessions" | "login" | "database" | "databases"
                        | "storage" | "cache" | "caches" | "upload" | "uploads" | "api"
                        | "apis" | "endpoint" | "endpoints" | "service" | "services" | "queue"
                        | "queues" => {
                            return RequestMatch::Strong;
                        }
                        "list" | "lists" | "lookup" | "lookups" | "fetch" | "sync" | "record"
                        | "records" => result = RequestMatch::Weak,
                        _ => {}
                    }
                }
            }
        }
        let Some(rest) = rest else { return result };
        text = rest.trim_start_matches('`');
        let ticks = 1 + rest.len() - text.len();
        if code == Some(ticks) {
            code = None;
        } else if code.is_none() {
            code = Some(ticks);
        }
    }
}

fn identifier_char(c: char) -> bool {
    word_char(c) || c == '$'
}

fn has_identifier(line: &str) -> bool {
    line.match_indices("fetch(").any(|(offset, _)| {
        line[..offset]
            .chars()
            .next_back()
            .is_none_or(|c| !identifier_char(c))
    }) || line.split(|c| !identifier_char(c)).any(|word| {
        matches!(
            word,
            "WebSocket" | "EventSource" | "localStorage" | "reqwest" | "redis"
        )
    })
}

pub(super) fn added_identifier(old: &str, new: &str) -> bool {
    super::adds_line(old, new, has_identifier)
}
