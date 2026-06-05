// 默认入口只显示运行方式；真正的聊天室程序在 src/bin 目录下。
fn main() {
    println!("run server: cargo run --bin chat-server -- 127.0.0.1:7070");
    println!("run client: cargo run --bin chat-client -- 127.0.0.1:7070 alice");
}
