//! Render the structural schema directly from the production field registry.
use loimi_core::Config;

fn main() {
    println!("# Loimi KDL · schema 1 字段参考\n");
    println!(
        "由 `cargo run --quiet -p loimi-core --example config_reference` 生成，不手工编辑。见[配置手册](configuration.md)。\n"
    );
    println!(
        "路径表示直接父节点与子节点。`root` 指文档顶层。次数按每个父节点单独计算；跨字段约束以 `loimi config check` 为准。\n"
    );
    println!("| 父节点 / 子节点 | 参数或结构 | 次数 |\n| --- | --- | --- |");
    for line in Config::kdl_reference().lines() {
        let mut parts = line.split_whitespace();
        let path = parts.next().unwrap();
        let kind = match parts.next().unwrap() {
            "Block" => "子节点块",
            "Name" => "名称 + 子节点块",
            "Id" => "线路 ID + 子节点块",
            "Domain" => "域名 + 子节点块",
            "Socket" => "IP:端口",
            "Socket4" => "IPv4:端口",
            "V4" => "IPv4",
            "Ip" => "IP",
            "Text" => "字符串",
            "Secret" => "敏感字符串",
            "Order" => "`first` / `last`",
            "Mode" => "`static` / `dhcp` / `pppoe`",
            "Bool" => "`#true` / `#false`",
            other => other,
        };
        let count = match parts.next().unwrap() {
            "*" => "0..n",
            "+" => "1..n",
            "?" => "0..1",
            "1" => "1",
            _ => unreachable!(),
        };
        println!("| `{path}` | {kind} | {count} |");
    }
}
