use std::env;
use std::io::{self, BufRead, BufReader, Write};
use std::net::TcpStream;
use std::thread;

#[derive(Debug, PartialEq, Eq)]
enum InputAction {
    Send(String),
    Local(String),
}

// 启动聊天室客户端：连接服务端后，从终端读取用户输入并发送协议命令。
fn main() -> io::Result<()> {
    let (server_addr, nickname) = read_args()?;
    let stream = TcpStream::connect(&server_addr)?;

    println!("connected to {server_addr}");

    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);

    let hello = format!("HELLO 1 {nickname}\n");
    writer.write_all(hello.as_bytes())?;

    let line = read_server_line(&mut reader)?;
    print!("{}", format_server_line(&line));

    if !is_welcome_line(&line) {
        return Ok(());
    }

    let users_line = read_server_line(&mut reader)?;
    print!("{}", format_server_line(&users_line));

    let reader_thread = thread::spawn(move || read_server_loop(reader));
    let stdin = io::stdin();

    loop {
        let mut input = String::new();
        stdin.read_line(&mut input)?;

        let Some(action) = build_input_action(&input) else {
            continue;
        };

        let command = match action {
            InputAction::Send(command) => command,
            InputAction::Local(message) => {
                print!("{message}");
                continue;
            }
        };

        writer.write_all(command.as_bytes())?;
        if command == "QUIT\n" {
            break;
        }
    }

    reader_thread
        .join()
        .expect("server reader thread panicked")?;

    Ok(())
}

// 从命令行读取服务端地址和昵称，例如：127.0.0.1:7070 alice。
fn read_args() -> io::Result<(String, String)> {
    let mut args = env::args().skip(1);
    let server_addr = args.next();
    let nickname = args.next();

    match (server_addr, nickname) {
        (Some(server_addr), Some(nickname)) => Ok((server_addr, nickname)),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: chat-client <server_addr> <nickname>",
        )),
    }
}

// 从服务端读取一行响应；读到 0 字节表示连接已被服务端关闭。
fn read_server_line(reader: &mut BufReader<TcpStream>) -> io::Result<String> {
    let mut line = String::new();
    let read_bytes = reader.read_line(&mut line)?;

    if read_bytes == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "server closed connection",
        ));
    }

    Ok(line)
}

// 后台持续读取服务端消息，广播消息会通过这里实时打印出来。
fn read_server_loop(mut reader: BufReader<TcpStream>) -> io::Result<()> {
    loop {
        let mut line = String::new();
        let read_bytes = reader.read_line(&mut line)?;

        if read_bytes == 0 {
            break;
        }

        print!("{}", format_server_line(&line));

        if line.starts_with("BYE ") {
            break;
        }
    }

    Ok(())
}

// 判断服务端首次响应是否为成功欢迎消息；失败时客户端不进入输入循环。
fn is_welcome_line(line: &str) -> bool {
    strip_input_line_ending(line).starts_with("WELCOME 1 ")
}

// 把用户输入转换成动作：要么发送协议命令，要么本地显示信息。
fn build_input_action(input: &str) -> Option<InputAction> {
    let input = strip_input_line_ending(input);

    if input.is_empty() {
        return None;
    }

    if input == "/help" {
        return Some(InputAction::Local(help_text()));
    }

    if input == "/who" {
        return Some(InputAction::Send("WHO\n".to_string()));
    }

    if input == "/quit" {
        return Some(InputAction::Send("QUIT\n".to_string()));
    }

    if let Some(new_nickname) = input.strip_prefix("/nick ") {
        return Some(InputAction::Send(format!("NICK {new_nickname}\n")));
    }

    if input == "/ping" {
        return Some(InputAction::Send("PING\n".to_string()));
    }

    Some(InputAction::Send(format!("SAY {input}\n")))
}

// 客户端本地帮助文本，不需要发送到服务端。
fn help_text() -> String {
    [
        "commands:\n",
        "  /help           show this help\n",
        "  /who            list online users\n",
        "  /nick <name>    change nickname\n",
        "  /ping           test server heartbeat\n",
        "  /quit           leave chat\n",
        "  anything else   send chat message\n",
    ]
    .concat()
}

// 去掉终端输入末尾的换行，并兼容 Windows 的 \r\n。
fn strip_input_line_ending(input: &str) -> &str {
    let input = input.strip_suffix('\n').unwrap_or(input);
    input.strip_suffix('\r').unwrap_or(input)
}

// 把服务端协议行转换成适合人阅读的终端文本。
fn format_server_line(line: &str) -> String {
    let line = strip_input_line_ending(line);

    if let Some(rest) = line.strip_prefix("WELCOME 1 ") {
        return format!("welcome, {rest}\n");
    }

    if let Some(rest) = line.strip_prefix("MSG ") {
        let mut parts = rest.splitn(2, ' ');
        let nickname = parts.next().unwrap_or("");
        let text = parts.next().unwrap_or("");

        return format!("[{nickname}] {text}\n");
    }

    if let Some(nickname) = line.strip_prefix("JOIN ") {
        return format!("* {nickname} joined\n");
    }

    if let Some(nickname) = line.strip_prefix("LEAVE ") {
        return format!("* {nickname} left\n");
    }

    if let Some(rest) = line.strip_prefix("RENAME ") {
        let mut parts = rest.splitn(2, ' ');
        let old_nickname = parts.next().unwrap_or("");
        let new_nickname = parts.next().unwrap_or("");

        return format!("* {old_nickname} is now {new_nickname}\n");
    }

    if let Some(users) = line.strip_prefix("USERS ") {
        return format!("users: {}\n", users.replace(',', ", "));
    }

    if let Some(rest) = line.strip_prefix("ERR ") {
        return format!("error: {rest}\n");
    }

    if let Some(message) = line.strip_prefix("BYE ") {
        return format!("bye: {message}\n");
    }

    if line == "PONG" {
        return "pong\n".to_string();
    }

    format!("{line}\n")
}

#[cfg(test)]
mod tests {
    use super::{InputAction, build_input_action, format_server_line, is_welcome_line};

    // 测试空行不会发送任何协议命令。
    #[test]
    fn ignores_empty_input() {
        assert_eq!(build_input_action("\n"), None);
    }

    // 测试普通文本会转换成 SAY 命令。
    #[test]
    fn builds_say_command() {
        assert_eq!(
            build_input_action("hello everyone\n"),
            Some(InputAction::Send("SAY hello everyone\n".to_string()))
        );
    }

    // 测试斜杠命令会转换成对应协议命令。
    #[test]
    fn builds_slash_commands() {
        assert_eq!(
            build_input_action("/who\n"),
            Some(InputAction::Send("WHO\n".to_string()))
        );
        assert_eq!(
            build_input_action("/quit\n"),
            Some(InputAction::Send("QUIT\n".to_string()))
        );
        assert_eq!(
            build_input_action("/ping\n"),
            Some(InputAction::Send("PING\n".to_string()))
        );
        assert_eq!(
            build_input_action("/nick bobby\n"),
            Some(InputAction::Send("NICK bobby\n".to_string()))
        );
    }

    // 测试 /help 是本地动作，不会发送给服务端。
    #[test]
    fn builds_help_action() {
        let action = build_input_action("/help\n").expect("/help should build an action");

        match action {
            InputAction::Local(message) => assert!(message.contains("/who")),
            InputAction::Send(command) => panic!("unexpected command: {command}"),
        }
    }

    // 测试只有 WELCOME 响应才会进入客户端输入循环。
    #[test]
    fn detects_welcome_line() {
        assert!(is_welcome_line("WELCOME 1 alice\n"));
        assert!(!is_welcome_line("ERR BAD_NICK invalid nickname\n"));
    }

    // 测试服务端协议行会显示成用户友好的文本。
    #[test]
    fn formats_server_lines() {
        assert_eq!(format_server_line("WELCOME 1 alice\n"), "welcome, alice\n");
        assert_eq!(format_server_line("MSG alice hello\n"), "[alice] hello\n");
        assert_eq!(format_server_line("JOIN bob\n"), "* bob joined\n");
        assert_eq!(format_server_line("LEAVE bob\n"), "* bob left\n");
        assert_eq!(
            format_server_line("RENAME bob bobby\n"),
            "* bob is now bobby\n"
        );
        assert_eq!(
            format_server_line("USERS alice,bob\n"),
            "users: alice, bob\n"
        );
        assert_eq!(
            format_server_line("ERR BAD_NICK invalid\n"),
            "error: BAD_NICK invalid\n"
        );
        assert_eq!(format_server_line("BYE bye\n"), "bye: bye\n");
        assert_eq!(format_server_line("PONG\n"), "pong\n");
    }
}
