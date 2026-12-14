# Loimi 更新日志

由 git-cliff 按 Git 标签生成。早期手写发布记录见[历史存档](docs/product/changelog-archive.md)。

## [0.6.1]

### 修复

- **proxy** · identify Loimi when fetching subscriptions
- **proxy** · track first replies and isolate node health by family and traffic class
- **proxy** · require fallback listeners and preserve ICMPv6 through extension headers
- **proxy** · preserve one-way UDP sessions without a reply

### 变更

- **verify** · run dual WAN DNS failover in the proxy gate

### 文档

- **proxy** · describe supported feed formats and transport constraints
- **proxy** · compare egress health and transparent handoff with dae and Landscape
- **proxy** · explain bound egress and passive health behavior

### 新增

- **proxy** · import and relay Shadowsocks AES-128-GCM feeds across client formats
- **proxy** · import SIP008 v1 Shadowsocks subscriptions
- **proxy** · bind subscriptions, node resolution and relays to a selected interface

### 测试

- **proxy** · verify bound egress, source port reuse and dual-stack path MTU
- **dns** · verify upstream failover preserves active TCP sessions
## [0.6.0]

### 修复

- **proxy** · retain pool cursors and node health across subscription refresh
- **proxy** · track local addresses and reclaim policy routes after daemon exit
- **webui** · contain interface search at narrow viewport widths

### 变更

- **harness** · share isolated WAN guest setup across traffic scenarios
- **verify** · include proxy KVM and classifier formatting in product gates

### 文档

- **proxy** · define v0.6.0 gateway acceptance criteria
- **config** · list proxy settings in generated schema
- **proxy** · explain egress rules, subscriptions and failure behavior
- **proxy** · record KVM evidence and deployment constraints

### 新增

- **proxy** · configure subscription-backed egress groups and route TCP and UDP through SOCKS5 or CONNECT
- **proxy** · intercept dual-stack LAN flows with TCX and supervise transparent relays
- **management** · expose authenticated proxy status via HTTP and CLI
- **webui** · display proxy sessions and subscription freshness

### 测试

- **proxy** · verify dual-stack relay, outage and cleanup in KVM
- **proxy** · cover crash recovery, local addresses and stale subscriptions
- **webui** · check proxy diagnostics across viewport sizes
## [0.5.1]

### 修复

- **make** · expose changelog targets in shell completion and help
- **release** · verify remote refs before retrying an atomic push

### 文档

- **release** · explain changelog generation and archive historical notes
- **changelog** · regenerate release history from Git tags
- **release** · explain version selection, approvals and recovery

### 新增

- **release** · generate and verify changelogs with git-cliff
- **release** · show local version status and prepare reviews on major, minor, patch and dev

### 测试

- **release** · verify changelog reproducibility across signed releases
- **make** · cover changelog completion in Make and Zsh
## [0.5.0]

### 修复

- **webui** · point LAN commands at loimi.kdl
- **config** · name KDL nodes in gateway diagnostics
- **cli** · describe WAN and LAN configuration as KDL nodes
- **webui** · display KDL field names and explain disabled LAN state

### 变更

- **packaging** · install KDL configuration and update systemd units

### 文档

- **config** · add schema reference generator and update LAN probe usage
- document schema 1 and native KDL deployment
- align gateway acceptance and fixture notes with KDL
- **agents** · defer compatibility planning until after v2.0.0

### 新增

- **config** · parse and emit schema 1 documents with KDL v2
- **cli** · bootstrap loimi.kdl and use it by default

### 测试

- **core** · exercise native KDL across gateway configuration domains
- **cli** · use KDL in command and management fixtures
- **vm** · provision isolated gateway scenarios with native KDL
- **webui** · launch browser fixtures with KDL configurations
- **docs** · check published configuration examples and schema paths
- **webui** · assert KDL labels in LAN guidance
## [0.4.3]

### 修复

- **dhcp** · bind the serving interface before claiming the UDP port

### 变更

- **lan** · use masquerade as the sole NAT switch across core and WebUI
- **vm** · verify built-in ownct without selectable NAT profiles
- retire TCX, map-in-map and timer probe workspaces and VM gates

### 文档

- **gateway** · document migration from legacy NAT selection
- describe TCX deployment and shared resource boundaries
- explain live TCX ordering and verification

### 新增

- **release** · enforce a three-release lifetime for independent probes
- **ownct** · migrate to Rust eBPF and coexist through ordered Aya TCX links
- **wan** · configure TCX attachment order through the authenticated UI
- **tcx** · enumerate live links and move owned programs between peers
- **webui** · drag Loimi between TCX instances per interface and direction

### 测试

- **vm** · verify TCX identity, coexistence and crash recovery
## [0.4.2]

### 变更

- **probes** · share toolchain preparation and workspace tests
- **make** · separate daily commands from the full target reference
- **make** · expose daily targets and group recipes and probe tests by domain

### 性能

- **test** · run both product crates with the parallel Rust harness
- **kvm** · isolate concurrent WAN cases and reuse the release build
- **make** · schedule independent suites concurrently and guard exclusive goals

### 新增

- **release** · commit major, minor, patch and dev bumps from Make
- **release** · sign version commits and bind local tags before publishing

### 测试

- **core** · isolate concurrent DNS sockets and LAN tracing
- **python** · run discovered suites in bounded worker processes
- **vm** · include signing and offline toolchain dependencies
## [0.4.0]

### 修复

- **verification** · isolate cleanup fixtures and resolve archived source references
- **gateway** · drain API-started LAN on shutdown and report IPv6 cleanup failures
- **webui** · restore running WAN settings after refresh and distinguish configured DNS
- **bootstrap** · drain local HTTP on termination and await updated WAN diagnostics
- **uplinks** · reselect recovered carrier without acquisition backoff
- **dnssec** · verify parent denial proofs before accepting unsigned delegations
- **network** · journal owned TC filters and static defaults across gateway crashes
- **test** · pass explicit protocol mode to shared PPP concentrator
- **ipv6** · repeat initial prefix advertisements and verify unique live PPP bindings
- **wan** · bound HTTP drain and verify carrier and next hop before committing
- **webui** · confirm online switches and focus invalid WAN fields
- **webui** · handle unpadded Trunk hashes while requiring SHA-384 integrity
- **ipv6** · tolerate bounded upstream RA gaps during PD renewal
- **wan** · require all weighted links before persisting an online candidate
- **api** · preserve accepted first requests during WAN handoff

### 变更

- **probes** · allow locked dependency downloads and support explicit offline builds
- **api** · format bounded drain diagnostic
- **dns** · name the LAN DNS service for its full role

### 性能

- **formal** · add Rust verification runner

### 文档

- align deployment and acceptance with verified gateway boundaries
- **release** · record dual-PD acceptance boundaries

### 新增

- **core** · replace netfilter with embedded ownct and add WAN, DHCP and DNS services
- **gateway** · supervise uplinks and expose WAN, policy and lease operations
- **webui** · configure and diagnose WAN and verify standalone and embedded assets
- **packaging** · preflight installation and roll back interrupted upgrades
- **gateway** · apply WAN generations with rollback, live quota gates and PPP IPv6CP
- **webui** · apply WAN modes online and verify kernel route rollback in Chrome

### 测试

- **gateway** · verify release payload with isolated WAN, NAT and lifecycle scenarios
- **vm** · reject stale kernel filters after API-driven restart
- replace formal runners with contract suites and bind independent review to candidate evidence
- **gateway** · require isolated route, dual-stack, policy and crash recovery scenarios
- **lan** · compare early mutant verdicts with complete event scans
- **gateway** · exercise concurrent delegated prefixes and real v0.3.0 rollback
- **wan** · retain full serial output on dual DHCP failure
- **contracts** · preserve historical first counterexamples
- **wan** · keep renewal probe distinct from post-apply checks
## [0.3.0]

### 新增

- deliver v0.3.0 LAN services and forwarding controls
## [0.2.0]

### 新增

- deliver v0.2.0 network write operations
## [0.1.0]

### 变更

- initial commit
- **ui** · documentation on design

### 文档

- make repository links portable
- reference dynamic verification evidence
- record isolated probe workspace verification

### 新增

- add multi-model verification foundation
- add Rust Aya TC ingress probe
- add map-in-map generation probe
- add bpf timer lifecycle probe
- deliver v0.1.0 gateway management slice
