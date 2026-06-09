use std::collections::{HashMap, HashSet};
use std::env;
use std::io::{self, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

use rust_chat::protocol::{
    ClientCommand, MAX_LINE_BYTES, ServerMessage, encode_server_message, is_valid_nickname,
    parse_client_command, parse_error_message,
};

struct FirstCommandResult {
    response: String,
    nickname: Option<String>,
}

struct RegisteredCommandResult {
    response: String,
    keep_running: bool,
    delivery: Delivery,
}

#[derive(Debug, PartialEq, Eq)]
enum Delivery {
    ToSelf,
    Broadcast,
}

type OnlineUsers = Arc<Mutex<HashSet<String>>>;
type ClientWriters = Arc<Mutex<HashMap<String, TcpStream>>>;

// 启动聊天室服务端：每个客户端连接由一个独立线程处理。
fn main() -> io::Result<()> {
    let bind_addr = read_bind_addr()?;
    let listener = TcpListener::bind(&bind_addr)?;
    let online_users = Arc::new(Mutex::new(HashSet::new()));
    let client_writers = Arc::new(Mutex::new(HashMap::new()));

    println!("chat-server listening on {bind_addr}");

    for stream_result in listener.incoming() {
        let stream = stream_result?;
        let peer_addr = stream.peer_addr()?;
        let online_users = Arc::clone(&online_users);
        let client_writers = Arc::clone(&client_writers);

        println!("client connected from {peer_addr}");
        thread::spawn(move || {
            if let Err(error) = handle_client(stream, online_users, client_writers) {
                eprintln!("client {peer_addr} error: {error}");
            }

            println!("client disconnected from {peer_addr}");
        });
    }

    Ok(())
}

// 处理单个客户端连接：先完成 HELLO，再循环处理后续命令。
fn handle_client(
    stream: TcpStream,
    online_users: OnlineUsers,
    client_writers: ClientWriters,
) -> io::Result<()> {
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);

    let Some(line) = read_protocol_line(&mut reader)? else {
        return Ok(());
    };
    println!("received: {line:?}");

    let first_result = handle_first_command(&line, &online_users);
    writer.write_all(first_result.response.as_bytes())?;

    let Some(mut nickname) = first_result.nickname else {
        return Ok(());
    };

    add_client_writer(&client_writers, &nickname, writer.try_clone()?);
    let join_message = encode_server_message(&ServerMessage::Join {
        nickname: nickname.clone(),
    });
    broadcast_message_except(&client_writers, &join_message, &nickname);

    loop {
        let Some(line) = read_protocol_line(&mut reader)? else {
            break;
        };
        println!("received: {line:?}");

        let old_nickname = nickname.clone();
        let result = handle_registered_command(&line, &mut nickname, &online_users);

        if old_nickname != nickname {
            rename_client_writer(&client_writers, &old_nickname, &nickname);
        }

        match result.delivery {
            Delivery::ToSelf => writer.write_all(result.response.as_bytes())?,
            Delivery::Broadcast => broadcast_message(&client_writers, &result.response),
        }

        if !result.keep_running {
            break;
        }
    }

    remove_online_user(&online_users, &nickname);
    remove_client_writer(&client_writers, &nickname);
    let leave_message = encode_server_message(&ServerMessage::Leave {
        nickname: nickname.clone(),
    });
    broadcast_message(&client_writers, &leave_message);

    Ok(())
}

// 读取一行协议消息，并在读取阶段限制最大长度，避免超长行占用过多内存。
fn read_protocol_line(reader: &mut BufReader<TcpStream>) -> io::Result<Option<String>> {
    let mut bytes = Vec::new();
    let max_wire_bytes = MAX_LINE_BYTES + 2;

    loop {
        let mut byte = [0_u8; 1];
        let read_bytes = reader.read(&mut byte)?;

        if read_bytes == 0 {
            if bytes.is_empty() {
                return Ok(None);
            }

            return Ok(Some(String::from_utf8_lossy(&bytes).into_owned()));
        }

        bytes.push(byte[0]);

        if byte[0] == b'\n' {
            return Ok(Some(String::from_utf8_lossy(&bytes).into_owned()));
        }

        if bytes.len() > max_wire_bytes {
            drain_until_line_end(reader)?;
            let overlong_line = format!("{}\n", "x".repeat(MAX_LINE_BYTES + 1));

            return Ok(Some(overlong_line));
        }
    }
}

fn drain_until_line_end(reader: &mut BufReader<TcpStream>) -> io::Result<()> {
    loop {
        let mut byte = [0_u8; 1];
        let read_bytes = reader.read(&mut byte)?;

        if read_bytes == 0 || byte[0] == b'\n' {
            return Ok(());
        }
    }
}

// 从命令行读取服务端监听地址，例如：127.0.0.1:7070。
fn read_bind_addr() -> io::Result<String> {
    env::args().nth(1).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: chat-server <bind_addr>",
        )
    })
}

// 处理客户端连接后的第一条命令；协议要求第一条必须是 HELLO。
fn handle_first_command(line: &str, online_users: &OnlineUsers) -> FirstCommandResult {
    let command = match parse_client_command(line) {
        Ok(command) => command,
        Err(error) => {
            let response = encode_server_message(&parse_error_message(error));

            return FirstCommandResult {
                response,
                nickname: None,
            };
        }
    };

    match command {
        ClientCommand::Hello { version, nickname } => {
            if version != "1" {
                return reject_first_command("BAD_VERSION", "unsupported protocol version");
            }

            if !is_valid_nickname(&nickname) {
                return reject_first_command("BAD_NICK", "invalid nickname");
            }

            if !add_online_user(online_users, &nickname) {
                return reject_first_command("NICK_IN_USE", "nickname already in use");
            }

            let mut response = encode_server_message(&ServerMessage::Welcome {
                nickname: nickname.clone(),
            });
            response.push_str(&encode_server_message(&ServerMessage::Users {
                nicknames: list_online_users(online_users),
            }));

            FirstCommandResult {
                response,
                nickname: Some(nickname),
            }
        }
        _ => reject_first_command("NOT_READY", "first command must be HELLO"),
    }
}

// 生成握手失败结果，调用方收到后会关闭当前连接。
fn reject_first_command(code: &str, message: &str) -> FirstCommandResult {
    FirstCommandResult {
        response: encode_server_message(&ServerMessage::Error {
            code: code.to_string(),
            message: message.to_string(),
        }),
        nickname: None,
    }
}

// 处理已经完成 HELLO 注册后的命令。
fn handle_registered_command(
    line: &str,
    nickname: &mut String,
    online_users: &OnlineUsers,
) -> RegisteredCommandResult {
    match parse_client_command(line) {
        Ok(ClientCommand::Ping) => continue_with(ServerMessage::Pong),
        Ok(ClientCommand::Who) => continue_with(ServerMessage::Users {
            nicknames: list_online_users(online_users),
        }),
        Ok(ClientCommand::Say { text }) => continue_with(ServerMessage::Message {
            nickname: nickname.clone(),
            text,
        })
        .broadcast(),
        Ok(ClientCommand::Nick { new_nickname }) => {
            if !is_valid_nickname(&new_nickname) {
                return continue_with(ServerMessage::Error {
                    code: "BAD_NICK".to_string(),
                    message: "invalid nickname".to_string(),
                });
            }

            if !rename_online_user(online_users, nickname, &new_nickname) {
                return continue_with(ServerMessage::Error {
                    code: "NICK_IN_USE".to_string(),
                    message: "nickname already in use".to_string(),
                });
            }

            let old_nickname = nickname.clone();
            *nickname = new_nickname.clone();

            continue_with(ServerMessage::Rename {
                old_nickname,
                new_nickname,
            })
            .broadcast()
        }
        Ok(ClientCommand::Quit) => RegisteredCommandResult {
            response: encode_server_message(&ServerMessage::Bye {
                message: "bye".to_string(),
            }),
            keep_running: false,
            delivery: Delivery::ToSelf,
        },
        Ok(_) => continue_with(ServerMessage::Error {
            code: "NOT_READY".to_string(),
            message: "command is not implemented yet".to_string(),
        }),
        Err(error) => continue_with(parse_error_message(error)),
    }
}

// 把昵称加入在线表；如果昵称已经存在，返回 false。
fn add_online_user(online_users: &OnlineUsers, nickname: &str) -> bool {
    let mut users = online_users.lock().expect("online users mutex poisoned");

    if users.contains(nickname) {
        return false;
    }

    users.insert(nickname.to_string());
    true
}

// 从在线表里移除昵称，通常在客户端退出或断线时调用。
fn remove_online_user(online_users: &OnlineUsers, nickname: &str) {
    let mut users = online_users.lock().expect("online users mutex poisoned");
    users.remove(nickname);
}

// 返回按字典序排序后的在线用户列表，方便测试和观察。
fn list_online_users(online_users: &OnlineUsers) -> Vec<String> {
    let users = online_users.lock().expect("online users mutex poisoned");
    let mut nicknames: Vec<String> = users.iter().cloned().collect();

    nicknames.sort();
    nicknames
}

// 修改在线表中的昵称；新昵称已经被占用时返回 false。
fn rename_online_user(online_users: &OnlineUsers, old_nickname: &str, new_nickname: &str) -> bool {
    let mut users = online_users.lock().expect("online users mutex poisoned");

    if users.contains(new_nickname) {
        return false;
    }

    users.remove(old_nickname);
    users.insert(new_nickname.to_string());
    true
}

// 保存客户端写入端，用于后续广播消息。
fn add_client_writer(client_writers: &ClientWriters, nickname: &str, writer: TcpStream) {
    let mut writers = client_writers
        .lock()
        .expect("client writers mutex poisoned");
    writers.insert(nickname.to_string(), writer);
}

// 移除客户端写入端，避免离线客户端继续收到广播。
fn remove_client_writer(client_writers: &ClientWriters, nickname: &str) {
    let mut writers = client_writers
        .lock()
        .expect("client writers mutex poisoned");
    writers.remove(nickname);
}

// 用户改名后，同步更新广播写入表里的昵称键。
fn rename_client_writer(client_writers: &ClientWriters, old_nickname: &str, new_nickname: &str) {
    let mut writers = client_writers
        .lock()
        .expect("client writers mutex poisoned");

    if let Some(writer) = writers.remove(old_nickname) {
        writers.insert(new_nickname.to_string(), writer);
    }
}

// 向所有在线客户端发送同一条协议消息。
fn broadcast_message(client_writers: &ClientWriters, message: &str) {
    let recipients = collect_client_writers(client_writers, None);
    write_to_recipients(client_writers, recipients, message);
}

fn collect_client_writers(
    client_writers: &ClientWriters,
    excluded_nickname: Option<&str>,
) -> Vec<(String, TcpStream)> {
    let writers = client_writers
        .lock()
        .expect("client writers mutex poisoned");

    writers
        .iter()
        .filter(|(nickname, _)| excluded_nickname != Some(nickname.as_str()))
        .filter_map(|(nickname, writer)| match writer.try_clone() {
            Ok(writer) => Some((nickname.clone(), writer)),
            Err(error) => {
                eprintln!("clone client writer error for {nickname}: {error}");
                None
            }
        })
        .collect()
}

fn write_to_recipients(
    client_writers: &ClientWriters,
    recipients: Vec<(String, TcpStream)>,
    message: &str,
) {
    let mut failed_nicknames = Vec::new();

    for (nickname, mut writer) in recipients {
        if let Err(error) = writer.write_all(message.as_bytes()) {
            eprintln!("broadcast error for {nickname}: {error}");
            failed_nicknames.push(nickname);
        }
    }

    remove_failed_client_writers(client_writers, failed_nicknames);
}

fn remove_failed_client_writers(client_writers: &ClientWriters, failed_nicknames: Vec<String>) {
    if failed_nicknames.is_empty() {
        return;
    }

    let mut writers = client_writers
        .lock()
        .expect("client writers mutex poisoned");

    for nickname in failed_nicknames {
        writers.remove(&nickname);
    }
}

// 向指定昵称以外的所有在线客户端发送消息，JOIN 通知会用到它。
fn broadcast_message_except(
    client_writers: &ClientWriters,
    message: &str,
    excluded_nickname: &str,
) {
    let recipients = collect_client_writers(client_writers, Some(excluded_nickname));
    write_to_recipients(client_writers, recipients, message);
}

// 生成普通命令的响应结果；默认响应后继续保持连接。
fn continue_with(message: ServerMessage) -> RegisteredCommandResult {
    RegisteredCommandResult {
        response: encode_server_message(&message),
        keep_running: true,
        delivery: Delivery::ToSelf,
    }
}

impl RegisteredCommandResult {
    // 把响应投递方式改成广播给所有在线客户端。
    fn broadcast(mut self) -> Self {
        self.delivery = Delivery::Broadcast;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ClientWriters, OnlineUsers, add_client_writer, handle_client, handle_first_command,
        handle_registered_command, list_online_users, read_protocol_line,
        remove_failed_client_writers, remove_online_user,
    };
    use std::collections::{HashMap, HashSet};
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    // 创建一个空的在线用户表，方便每个测试独立运行。
    fn new_online_users() -> OnlineUsers {
        Arc::new(Mutex::new(HashSet::new()))
    }

    // 测试合法 HELLO 会得到 WELCOME 和当前在线用户列表。
    #[test]
    fn handles_valid_hello() {
        let online_users = new_online_users();
        let result = handle_first_command("HELLO 1 alice\n", &online_users);

        assert_eq!(result.nickname, Some("alice".to_string()));
        assert_eq!(result.response, "WELCOME 1 alice\nUSERS alice\n");
        assert_eq!(list_online_users(&online_users), vec!["alice".to_string()]);
    }

    // 测试协议版本不是 1 时会返回 BAD_VERSION。
    #[test]
    fn rejects_bad_version() {
        let online_users = new_online_users();
        let result = handle_first_command("HELLO 2 alice\n", &online_users);

        assert_eq!(result.nickname, None);
        assert_eq!(
            result.response,
            "ERR BAD_VERSION unsupported protocol version\n"
        );
    }

    // 测试非法昵称会返回 BAD_NICK。
    #[test]
    fn rejects_bad_nickname() {
        let online_users = new_online_users();
        let result = handle_first_command("HELLO 1 张三\n", &online_users);

        assert_eq!(result.nickname, None);
        assert_eq!(result.response, "ERR BAD_NICK invalid nickname\n");
    }

    // 测试重复昵称会被拒绝。
    #[test]
    fn rejects_duplicate_nickname() {
        let online_users = new_online_users();

        handle_first_command("HELLO 1 alice\n", &online_users);
        let result = handle_first_command("HELLO 1 alice\n", &online_users);

        assert_eq!(result.nickname, None);
        assert_eq!(result.response, "ERR NICK_IN_USE nickname already in use\n");
    }

    // 测试第一条命令不是 HELLO 时会返回 NOT_READY。
    #[test]
    fn rejects_non_hello_first_command() {
        let online_users = new_online_users();
        let result = handle_first_command("PING\n", &online_users);

        assert_eq!(result.nickname, None);
        assert_eq!(
            result.response,
            "ERR NOT_READY first command must be HELLO\n"
        );
    }

    // 测试未知命令会返回 UNKNOWN_COMMAND。
    #[test]
    fn rejects_unknown_command_after_hello() {
        let online_users = new_online_users();
        let mut nickname = "alice".to_string();
        let result = handle_registered_command("HELLOOO\n", &mut nickname, &online_users);

        assert!(result.keep_running);
        assert_eq!(result.response, "ERR UNKNOWN_COMMAND unknown command\n");
    }

    // 测试注册成功之后，PING 会得到 PONG。
    #[test]
    fn handles_ping_after_hello() {
        let online_users = new_online_users();
        let mut nickname = "alice".to_string();
        let result = handle_registered_command("PING\n", &mut nickname, &online_users);

        assert!(result.keep_running);
        assert_eq!(result.response, "PONG\n");
    }

    // 测试注册成功之后，WHO 会返回当前在线用户。
    #[test]
    fn handles_who_after_hello() {
        let online_users = new_online_users();
        let mut nickname = "alice".to_string();

        handle_first_command("HELLO 1 alice\n", &online_users);
        handle_first_command("HELLO 1 bob\n", &online_users);

        let result = handle_registered_command("WHO\n", &mut nickname, &online_users);

        assert!(result.keep_running);
        assert_eq!(result.response, "USERS alice,bob\n");
    }

    // 测试注册成功之后，SAY 会带上当前昵称变成 MSG。
    #[test]
    fn handles_say_after_hello() {
        let online_users = new_online_users();
        let mut nickname = "alice".to_string();
        let result = handle_registered_command("SAY hello\n", &mut nickname, &online_users);

        assert!(result.keep_running);
        assert_eq!(result.response, "MSG alice hello\n");
    }

    // 测试聊天正文超过限制时会返回 TEXT_TOO_LONG。
    #[test]
    fn rejects_say_text_too_long() {
        let online_users = new_online_users();
        let mut nickname = "alice".to_string();
        let line = format!("SAY {}\n", "x".repeat(1001));
        let result = handle_registered_command(&line, &mut nickname, &online_users);

        assert!(result.keep_running);
        assert_eq!(result.response, "ERR TEXT_TOO_LONG message too long\n");
    }

    // 测试注册成功之后，NICK 会更新当前昵称并返回 RENAME。
    #[test]
    fn handles_nick_after_hello() {
        let online_users = new_online_users();
        let mut nickname = "alice".to_string();

        handle_first_command("HELLO 1 alice\n", &online_users);
        let result = handle_registered_command("NICK bobby\n", &mut nickname, &online_users);

        assert!(result.keep_running);
        assert_eq!(result.response, "RENAME alice bobby\n");
        assert_eq!(nickname, "bobby");
        assert_eq!(list_online_users(&online_users), vec!["bobby".to_string()]);
    }

    // 测试 NICK 使用非法昵称时不会更新当前昵称。
    #[test]
    fn rejects_bad_nick_after_hello() {
        let online_users = new_online_users();
        let mut nickname = "alice".to_string();
        let result = handle_registered_command("NICK 张三\n", &mut nickname, &online_users);

        assert!(result.keep_running);
        assert_eq!(result.response, "ERR BAD_NICK invalid nickname\n");
        assert_eq!(nickname, "alice");
    }

    // 测试 NICK 改成已存在的昵称时会被拒绝。
    #[test]
    fn rejects_nick_in_use_after_hello() {
        let online_users = new_online_users();
        let mut nickname = "alice".to_string();

        handle_first_command("HELLO 1 alice\n", &online_users);
        handle_first_command("HELLO 1 bob\n", &online_users);
        let result = handle_registered_command("NICK bob\n", &mut nickname, &online_users);

        assert!(result.keep_running);
        assert_eq!(result.response, "ERR NICK_IN_USE nickname already in use\n");
        assert_eq!(nickname, "alice");
    }

    // 测试注册成功之后，QUIT 会得到 BYE 并结束当前连接。
    #[test]
    fn handles_quit_after_hello() {
        let online_users = new_online_users();
        let mut nickname = "alice".to_string();
        let result = handle_registered_command("QUIT\n", &mut nickname, &online_users);

        assert!(!result.keep_running);
        assert_eq!(result.response, "BYE bye\n");
    }

    // 测试用户离开时会从在线表移除。
    #[test]
    fn removes_user_after_disconnect() {
        let online_users = new_online_users();

        handle_first_command("HELLO 1 alice\n", &online_users);
        remove_online_user(&online_users, "alice");

        assert!(list_online_users(&online_users).is_empty());
    }

    // 测试读取阶段会限制超长协议行，并把它交给解析层返回 BAD_FORMAT。
    #[test]
    fn protocol_reader_limits_overlong_lines() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
        let addr = listener.local_addr().expect("read test listener addr");
        let writer_thread = thread::spawn(move || {
            let mut stream = TcpStream::connect(addr).expect("connect test listener");
            writeln!(stream, "{}", "x".repeat(5000)).expect("write overlong line");
        });

        let (stream, _) = listener.accept().expect("accept test stream");
        let mut reader = BufReader::new(stream);
        let line = read_protocol_line(&mut reader)
            .expect("read protocol line")
            .expect("line should exist");

        writer_thread.join().expect("writer thread should finish");
        assert!(line.len() > super::MAX_LINE_BYTES);
    }

    // 测试失败昵称会从客户端写入表里清理掉。
    #[test]
    fn removes_failed_client_writer() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
        let addr = listener.local_addr().expect("read test listener addr");
        let stream = TcpStream::connect(addr).expect("connect test listener");
        let (_peer, _) = listener.accept().expect("accept test stream");

        let client_writers: ClientWriters = Arc::new(Mutex::new(HashMap::new()));
        add_client_writer(&client_writers, "alice", stream);

        remove_failed_client_writers(&client_writers, vec!["alice".to_string()]);

        let writers = client_writers
            .lock()
            .expect("client writers mutex poisoned");
        assert!(!writers.contains_key("alice"));
    }

    // 端到端覆盖最低验收流程：加入、互聊、查询、改名和退出通知。
    #[test]
    fn runs_two_client_chat_flow_over_tcp() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test chat server");
        let addr = listener.local_addr().expect("read chat server addr");
        let online_users = Arc::new(Mutex::new(HashSet::new()));
        let client_writers: ClientWriters = Arc::new(Mutex::new(HashMap::new()));

        let server_thread = {
            let online_users = Arc::clone(&online_users);
            let client_writers = Arc::clone(&client_writers);

            thread::spawn(move || {
                for _ in 0..2 {
                    let (stream, _) = listener.accept().expect("accept chat client");
                    let online_users = Arc::clone(&online_users);
                    let client_writers = Arc::clone(&client_writers);

                    thread::spawn(move || {
                        handle_client(stream, online_users, client_writers)
                            .expect("handle chat client");
                    });
                }
            })
        };

        let mut alice = connect_test_client(addr.to_string(), "alice");
        assert_eq!(read_line(&mut alice), "WELCOME 1 alice\n");
        assert_eq!(read_line(&mut alice), "USERS alice\n");

        let mut bob = connect_test_client(addr.to_string(), "bob");
        assert_eq!(read_line(&mut bob), "WELCOME 1 bob\n");
        assert_eq!(read_line(&mut bob), "USERS alice,bob\n");
        assert_eq!(read_line(&mut alice), "JOIN bob\n");

        write!(alice.get_mut(), "SAY hello bob\n").expect("alice says hello");
        assert_eq!(read_line(&mut alice), "MSG alice hello bob\n");
        assert_eq!(read_line(&mut bob), "MSG alice hello bob\n");

        write!(bob.get_mut(), "SAY hello alice\n").expect("bob says hello");
        assert_eq!(read_line(&mut alice), "MSG bob hello alice\n");
        assert_eq!(read_line(&mut bob), "MSG bob hello alice\n");

        write!(bob.get_mut(), "WHO\n").expect("bob asks who");
        assert_eq!(read_line(&mut bob), "USERS alice,bob\n");

        write!(bob.get_mut(), "NICK bobby\n").expect("bob renames");
        assert_eq!(read_line(&mut alice), "RENAME bob bobby\n");
        assert_eq!(read_line(&mut bob), "RENAME bob bobby\n");

        write!(bob.get_mut(), "QUIT\n").expect("bob quits");
        assert_eq!(read_line(&mut bob), "BYE bye\n");
        assert_eq!(read_line(&mut alice), "LEAVE bobby\n");

        write!(alice.get_mut(), "QUIT\n").expect("alice quits");
        assert_eq!(read_line(&mut alice), "BYE bye\n");
        server_thread
            .join()
            .expect("server accept loop should finish");
    }

    fn connect_test_client(addr: String, nickname: &str) -> BufReader<TcpStream> {
        let mut stream = TcpStream::connect(addr).expect("connect chat server");
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("set read timeout");
        writeln!(stream, "HELLO 1 {nickname}").expect("send hello");

        BufReader::new(stream)
    }

    fn read_line(reader: &mut BufReader<TcpStream>) -> String {
        let mut line = String::new();
        reader.read_line(&mut line).expect("read test line");
        line
    }
}
