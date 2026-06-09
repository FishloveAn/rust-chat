# Rust CLI 聊天室

这是一个基于 RCCP/1 协议的命令行聊天室，包含服务端和客户端两个程序。

## 运行方式

启动服务端：

```bash
cargo run --bin chat-server -- 127.0.0.1:7070
```

启动两个客户端：

```bash
cargo run --bin chat-client -- 127.0.0.1:7070 alice
cargo run --bin chat-client -- 127.0.0.1:7070 bob
```

默认入口只会提示运行方式：

```bash
cargo run
```

## 客户端命令

```text
/help              显示帮助
/who               查看在线用户
/nick <new_name>   修改昵称
/ping              心跳测试
/quit              退出聊天室
```

输入普通文本时，会作为聊天消息发送给聊天室内所有在线用户。

## 手工演示步骤

准备三个终端窗口。

终端 1 启动服务端：

```bash
cargo run --bin chat-server -- 127.0.0.1:7070
```

终端 2 启动 alice：

```bash
cargo run --bin chat-client -- 127.0.0.1:7070 alice
```

终端 3 启动 bob：

```bash
cargo run --bin chat-client -- 127.0.0.1:7070 bob
```

建议按下面顺序演示：

```text
bob 加入后，alice 看到：* bob joined
alice 输入：hello bob
bob 看到：[alice] hello bob
bob 输入：hello alice
alice 看到：[bob] hello alice
bob 输入：/who
bob 看到：users: alice, bob
bob 输入：/nick bobby
alice 和 bob 都看到：* bob is now bobby
bob 输入：/quit
alice 看到：* bobby left
```

## 已覆盖的验收流程

自动化测试已经覆盖以下流程：

- alice 和 bob 同时连接同一个服务端。
- bob 加入时，alice 收到 `JOIN bob`。
- alice 和 bob 可以互相发送并接收聊天消息。
- `WHO` 返回按字典序排序的在线用户。
- `NICK bobby` 后所有人收到改名通知。
- `QUIT` 后其他在线用户收到离开通知。
- 服务端在读取阶段限制超长协议行，避免超长输入先被完整读入内存。

运行测试：

```bash
cargo test
```

如果当前文件系统不支持 Cargo incremental cache 的硬链接，可以在 PowerShell 使用下面的命令获得更干净的测试输出：

```powershell
$env:CARGO_INCREMENTAL='0'; cargo test
```
