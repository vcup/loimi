# v0.6.0 透明接管与回程对照

本地静态核查 Landscape `22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1` 与 Loimi `85312bf484cb5895d6e36ce2f386f1949f2faffb`。以下为待验证风险，未跑包。

1. **TCP 回退缺少监听态校验。** Landscape `landscape-ebpf/src/bpf/tproxy.bpf.c:51–56,72–97` 允许原元组命中已有连接，但回退到代理端口时拒绝非 LISTEN。Loimi `bpf/proxy/src/main.rs:89–122` 回退到环回代理端口后仅判空。若回退元组恰好匹配已连接套接字，可能误投。隔离 KVM 中让同一客户端复用源端口访问不同目标，构造环回元组冲突，验证无串流且正常握手 ACK 仍能送达。
2. **ICMP 回程缺少独立策略标记。** Landscape `landscape-ebpf/src/bpf/tproxy.bpf.c:135–141` 对 ICMP/ICMPv6 可丢弃或打独立标记放行。Loimi `bpf/proxy/src/main.rs:36–39,54–60,127` 对普通 ICMP 直接 NEXT，仅接管成功后打代理标记。多出口下相关差错报文的选路取决于后续路径。建议双 WAN 降低一侧 MTU，核对 IPv4 需分片和 IPv6 Packet Too Big 回到正确发包端，连接能调整包长，差错包不送入代理监听端口。
