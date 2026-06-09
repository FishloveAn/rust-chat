pub const MAX_LINE_BYTES: usize = 4096;
const MAX_TEXT_BYTES: usize = 1000;

#[derive(Debug, PartialEq, Eq)]
pub enum ClientCommand {
    Hello { version: String, nickname: String },
    Say { text: String },
    Who,
    Nick { new_nickname: String },
    Quit,
    Ping,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ServerMessage {
    Welcome {
        nickname: String,
    },
    Message {
        nickname: String,
        text: String,
    },
    Join {
        nickname: String,
    },
    Leave {
        nickname: String,
    },
    Rename {
        old_nickname: String,
        new_nickname: String,
    },
    Users {
        nicknames: Vec<String>,
    },
    Error {
        code: String,
        message: String,
    },
    Bye {
        message: String,
    },
    Pong,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    BadFormat,
    LineTooLong,
    TextTooLong,
    UnknownCommand,
}

// 把服务端消息编码成 RCCP/1 协议行，返回值会自动带上结尾的 \n。
pub fn encode_server_message(message: &ServerMessage) -> String {
    match message {
        ServerMessage::Welcome { nickname } => format!("WELCOME 1 {nickname}\n"),
        ServerMessage::Message { nickname, text } => format!("MSG {nickname} {text}\n"),
        ServerMessage::Join { nickname } => format!("JOIN {nickname}\n"),
        ServerMessage::Leave { nickname } => format!("LEAVE {nickname}\n"),
        ServerMessage::Rename {
            old_nickname,
            new_nickname,
        } => {
            format!("RENAME {old_nickname} {new_nickname}\n")
        }
        ServerMessage::Users { nicknames } => format!("USERS {}\n", nicknames.join(",")),
        ServerMessage::Error { code, message } => format!("ERR {code} {message}\n"),
        ServerMessage::Bye { message } => format!("BYE {message}\n"),
        ServerMessage::Pong => "PONG\n".to_string(),
    }
}

// 解析客户端发来的一行协议文本，成功时返回对应的客户端命令。
pub fn parse_client_command(line: &str) -> Result<ClientCommand, ParseError> {
    let line = strip_line_ending(line);

    if line.len() > MAX_LINE_BYTES {
        return Err(ParseError::LineTooLong);
    }

    if let Some(rest) = line.strip_prefix("HELLO ") {
        let mut parts = rest.splitn(2, ' ');
        let version = parts.next().ok_or(ParseError::BadFormat)?;
        let nickname = parts.next().ok_or(ParseError::BadFormat)?;

        if version.is_empty() || nickname.is_empty() {
            return Err(ParseError::BadFormat);
        }

        return Ok(ClientCommand::Hello {
            version: version.to_string(),
            nickname: nickname.to_string(),
        });
    }

    if let Some(text) = line.strip_prefix("SAY ") {
        if text.len() > MAX_TEXT_BYTES {
            return Err(ParseError::TextTooLong);
        }

        return Ok(ClientCommand::Say {
            text: text.to_string(),
        });
    }

    if line == "WHO" {
        return Ok(ClientCommand::Who);
    }

    if let Some(new_nickname) = line.strip_prefix("NICK ") {
        if new_nickname.is_empty() {
            return Err(ParseError::BadFormat);
        }

        return Ok(ClientCommand::Nick {
            new_nickname: new_nickname.to_string(),
        });
    }

    if line == "QUIT" {
        return Ok(ClientCommand::Quit);
    }

    if line == "PING" {
        return Ok(ClientCommand::Ping);
    }

    Err(ParseError::UnknownCommand)
}

// 把解析错误转换成协议规定的错误码和错误信息。
pub fn parse_error_message(error: ParseError) -> ServerMessage {
    match error {
        ParseError::BadFormat | ParseError::LineTooLong => ServerMessage::Error {
            code: "BAD_FORMAT".to_string(),
            message: "bad command".to_string(),
        },
        ParseError::TextTooLong => ServerMessage::Error {
            code: "TEXT_TOO_LONG".to_string(),
            message: "message too long".to_string(),
        },
        ParseError::UnknownCommand => ServerMessage::Error {
            code: "UNKNOWN_COMMAND".to_string(),
            message: "unknown command".to_string(),
        },
    }
}

// 去掉协议行尾的 \n，并兼容 Windows 常见的 \r\n。
fn strip_line_ending(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
}

// 校验昵称是否符合 RCCP/1 协议要求：[A-Za-z0-9_-]{1,20}
pub fn is_valid_nickname(nickname: &str) -> bool {
    if nickname.is_empty() || nickname.len() > 20 {
        return false;
    }

    for ch in nickname.chars() {
        let is_valid_char = ch.is_ascii_alphanumeric() || ch == '_' || ch == '-';

        if !is_valid_char {
            return false;
        }
    }

    true
}

#[cfg(test)]
mod tests {
    use super::{
        ClientCommand, ParseError, ServerMessage, encode_server_message, is_valid_nickname,
        parse_client_command,
    };

    // 测试合法昵称能通过校验。
    #[test]
    fn valid_nicknames_are_allowed() {
        assert!(is_valid_nickname("alice"));
        assert!(is_valid_nickname("bob_123"));
        assert!(is_valid_nickname("rust-dev"));
        assert!(is_valid_nickname("A1"));
    }

    // 测试空昵称、非法字符、中文和超长昵称都会被拒绝。
    #[test]
    fn invalid_nicknames_are_rejected() {
        assert!(!is_valid_nickname(""));
        assert!(!is_valid_nickname("alice bob"));
        assert!(!is_valid_nickname("alice!"));
        assert!(!is_valid_nickname("张三"));
        assert!(!is_valid_nickname("abcdefghijklmnopqrstu"));
    }

    // 测试 HELLO 命令能解析出协议版本和昵称。
    #[test]
    fn parses_hello_command() {
        let command = parse_client_command("HELLO 1 alice\n");

        assert_eq!(
            command,
            Ok(ClientCommand::Hello {
                version: "1".to_string(),
                nickname: "alice".to_string(),
            })
        );
    }

    // 测试 SAY 正文不会被 trim，正文里的前后空格会被保留。
    #[test]
    fn parses_say_command_without_trimming_text() {
        let command = parse_client_command("SAY  hello rust  \r\n");

        assert_eq!(
            command,
            Ok(ClientCommand::Say {
                text: " hello rust  ".to_string(),
            })
        );
    }

    // 测试没有参数的简单命令。
    #[test]
    fn parses_simple_commands() {
        assert_eq!(parse_client_command("WHO"), Ok(ClientCommand::Who));
        assert_eq!(parse_client_command("QUIT"), Ok(ClientCommand::Quit));
        assert_eq!(parse_client_command("PING"), Ok(ClientCommand::Ping));
    }

    // 测试 NICK 命令能解析出新昵称。
    #[test]
    fn parses_nick_command() {
        let command = parse_client_command("NICK bobby");

        assert_eq!(
            command,
            Ok(ClientCommand::Nick {
                new_nickname: "bobby".to_string(),
            })
        );
    }

    // 测试格式不完整的命令会返回 BadFormat。
    #[test]
    fn rejects_bad_format() {
        assert_eq!(parse_client_command("HELLO 1"), Err(ParseError::BadFormat));
        assert_eq!(parse_client_command("NICK "), Err(ParseError::BadFormat));
    }

    // 测试未定义的命令会返回 UnknownCommand。
    #[test]
    fn rejects_unknown_command() {
        assert_eq!(
            parse_client_command("HELLOOO 1 alice"),
            Err(ParseError::UnknownCommand)
        );
    }

    // 测试超过最大单行长度会被拒绝。
    #[test]
    fn rejects_line_too_long() {
        let line = format!("PING{}", "x".repeat(4097));

        assert_eq!(parse_client_command(&line), Err(ParseError::LineTooLong));
    }

    // 测试聊天正文超过 1000 字节会被拒绝。
    #[test]
    fn rejects_text_too_long() {
        let line = format!("SAY {}", "x".repeat(1001));

        assert_eq!(parse_client_command(&line), Err(ParseError::TextTooLong));
    }

    // 测试欢迎、聊天消息、在线用户列表的编码结果。
    #[test]
    fn encodes_server_messages() {
        assert_eq!(
            encode_server_message(&ServerMessage::Welcome {
                nickname: "alice".to_string(),
            }),
            "WELCOME 1 alice\n"
        );

        assert_eq!(
            encode_server_message(&ServerMessage::Message {
                nickname: "alice".to_string(),
                text: "hello bob".to_string(),
            }),
            "MSG alice hello bob\n"
        );

        assert_eq!(
            encode_server_message(&ServerMessage::Users {
                nicknames: vec!["alice".to_string(), "bob".to_string()],
            }),
            "USERS alice,bob\n"
        );
    }

    // 测试加入、离开、改名通知的编码结果。
    #[test]
    fn encodes_status_messages() {
        assert_eq!(
            encode_server_message(&ServerMessage::Join {
                nickname: "bob".to_string(),
            }),
            "JOIN bob\n"
        );

        assert_eq!(
            encode_server_message(&ServerMessage::Leave {
                nickname: "bob".to_string(),
            }),
            "LEAVE bob\n"
        );

        assert_eq!(
            encode_server_message(&ServerMessage::Rename {
                old_nickname: "bob".to_string(),
                new_nickname: "bobby".to_string(),
            }),
            "RENAME bob bobby\n"
        );
    }

    // 测试错误、退出和心跳响应的编码结果。
    #[test]
    fn encodes_error_bye_and_pong() {
        assert_eq!(
            encode_server_message(&ServerMessage::Error {
                code: "BAD_NICK".to_string(),
                message: "invalid nickname".to_string(),
            }),
            "ERR BAD_NICK invalid nickname\n"
        );

        assert_eq!(
            encode_server_message(&ServerMessage::Bye {
                message: "bye".to_string(),
            }),
            "BYE bye\n"
        );

        assert_eq!(encode_server_message(&ServerMessage::Pong), "PONG\n");
    }
}
