# loimi 更新日志

由 git-cliff 按 Git 标签生成。早期手写发布记录见[历史存档](docs/product/changelog-archive.md)。

## [Unreleased]

### 修复

- **config** · allow startup without a DNS upstream
- **network** · relax over-defensive startup, ownership and lifecycle failures
- **network** · do not treat a disabled LAN as a waiting data plane
- **lan** · DNS bind failure is not a whole-slice outage
- **harness** · TLS-only 3-VM scene and release LAN on exit
- **serve** · bound SIGTERM teardown and keep WAN readback live across generations

### 变更

- deploy management state in /var/lib/loimi and extend VM tooling
- relax proxy lease and WAN ipv6 availability policy
- **network** · one long-lived management plane for weighted and primary-backup
- use lowercase loimi in runtime and deployment
- **webui** · use lowercase loimi brand and CSRF header

### 文档

- document the remote management surface and the v0.8.0 redesign
- update entry points for the v0.8.0 WebUI and new checks
- point LAN design note at rebaselined Python model
- publish weighted supervision and long-lived management plane
- setup-matt-pocock-skills
- add configuration composition glossary
- require two-space indentation
- use lowercase loimi in product documentation

### 新增

- **core** · expose routing, interface topology and DNS attempt evidence
- **proxy** · support a writable subscription-store fragment
- **core** · add management TLS config and the bounded operation list
- add remote management auth, TLS and admin commands
- expose observability sampling and bounded operations APIs
- **webui** · add the v0.8.0 design tokens and composed stylesheet
- **webui** · define 39 views and 62 capabilities as generated metadata
- **webui** · add pure routing, formatting, models and chart geometry modules
- **webui** · add the authenticated API seam, app state and shell
- **webui** · add hand-written canvas and WebGL2 visualizations
- **webui** · replace the legacy UI with the 39 redesigned views
- **network** · tolerate existing WAN and LAN configuration
- **pppoe** · manage credentials in loimi config

### 测试

- exercise remote management auth, operations, subscriptions and observability
- **webui** · enforce token, style, chart and view contracts
- **webui** · rewrite the browser gate and real-binary scripts for the new UI
- **network** · cover coexistence states and deferred proxy failure
- **contracts** · rebaseline LAN formal models to relaxed semantics
- **lan-contract** · rebaseline Python formal model to current LAN failure domains
## [0.6.3]

### 修复

- **AGENTS.md** · falsy instruction
- **governance** · resolve relative ledger paths before locking state
- **client** · preserve DNS, WAN and proxy check diagnostics

### 文档

- **cli** · document gateway workflows and shell setup
- **wan** · distinguish operator workflows from isolated lab scenarios
- **product** · define command line acceptance criteria

### 新增

- **cli** · replace local JSON requests with quota and maintenance commands
- **cli** · group gateway commands and provide terminal and JSON views
- **cli** · generate and install native completions for six shells
- **packaging** · deploy shell completions alongside the gateway

### 测试

- **wan** · isolate routing experiments in a dedicated lab driver
- **completion** · exercise native candidates and installation rollback
- **governance** · verify quota and maintenance workflows without stdin
- **cli** · exercise grouped gateway commands and explicit quickstart
## [0.6.2]

### 修复

- **proxy** · discard superseded connection health observations
- **proxy** · reject exhausted automatic groups and count no-alive decisions
- **proxy** · restore undated provider snapshots with authorization checks
- **proxy** · cap encoded subscription snapshots before route publication
- **proxy** · retain path health across account metadata updates
- **proxy** · cancel outstanding probes on subscription replacement
- **proxy** · correlate passive DNS health without closing active UDP flows
- **proxy** · start reply timeout after the first successful upstream write
- **proxy** · bound expanded rule work and reject unresolved domain regexes
- **proxy** · verify bound source addresses and refresh due node providers independently
- **dns** · activate projections on publish and revoke filtered synthetic addresses
- **proxy** · retry bound downloads across address families before HTTP delivery
- **proxy** · validate Shadowsocks 2022 greeting padding before transmission
- **cli** · cap detailed logging for credential-bearing transports
- **proxy** · enforce local GeoSite DNS policy and time replies after send
- **proxy** · fence DNS cache, projections and fake replies across route changes
- **dns** · enforce authorized rule sets and reject empty upstream intersections
- **proxy** · disregard ECH outer names in TLS and QUIC routing
- **proxy** · cancel pending dials on route retirement
- **proxy** · fence pending dials across rapid pause and resume
- **proxy** · cancel pending dials and probes at account expiry
- **proxy** · select compatible permitted next hops for SOCKS4 chains
- **proxy** · retry permitted Shadowsocks UDP endpoints before sending
- **proxy** · identify unsupported UDP chain hops before dialing
- **dns** · preserve projection deadlines and suppress ambiguous overflow hints
- **proxy** · reject MPTCP when subflows could bypass egress restrictions
- **proxy** · reject overlapping mark rules before route installation
- **proxy** · check earlier default routes and exclude output-only rules
- **proxy** · stop when the LAN capture link disappears
- **proxy** · isolate DNS projection retirement and reject ambiguous aliases
- **proxy** · include authorized resolver alternatives in affinity paths
- **proxy** · keep forwarding while subscription snapshots persist
- **proxy** · isolate group selection and reload storage from forwarding
- **proxy** · keep existing fake address lookups independent of bitmap writes
- **proxy** · fail closed on busy fake address reservation storage
- **proxy** · preserve management conflict categories in API and CLI
- **vm** · bind embedded proxy and WebUI inputs to gateway evidence
- **proxy** · handle interim HTTP responses before CONNECT tunnel establishment
- **proxy** · ignore both IDs on unfragmented Hysteria 2 datagrams
- **proxy** · match WebSocket upgrade tokens and flush close replies before EOF
- **proxy** · enforce RFC 7617 credential syntax and verify CONNECT authority bytes
- **proxy** · inspect coalesced QUIC Initials and ACK ranges and reject literal SNI
- **proxy** · start SIP022 packet IDs at zero and isolate unrelated replies
- **dns** · reject ambiguous alias chains before assigning fake addresses
- **webui** · retain busy proxy selections and reread only on revision conflicts
- **proxy** · isolate node-only DNS parsing from ungranted LAN settings
- **proxy** · validate resource grants and incompatible MPTCP binding before refresh
- **proxy** · validate delegated fake IP filters before publishing DNS policies
- **proxy** · count only authorized node sources against refresh limits
- **proxy** · scope rule resource parsing and limits to local grants
- **proxy** · bracket IPv6 literals in HTTP transport authorities
- **proxy** · keep idle TUIC and Hysteria tunnels alive across stream lifetimes
- **proxy** · recover verified staging files after interrupted snapshot publication
- **proxy** · prevent immediate SOCKS UDP relay tuple reuse after control close
- **proxy** · keep DNS health timeouts from resetting UDP idle deadlines
- **proxy** · retry due resource batches without refetching the parent feed
- **proxy** · preserve SIP008 remaining quota with partial account headers
- **proxy** · combine header usage with standalone SIP008 remaining bytes
- **proxy** · normalize subscription envelopes before dispatching native JSON and profiles
- **proxy** · distinguish nonempty filename parameters from quoted metadata
- **proxy** · reserve retained rule bytes before downloading due providers
- **proxy** · require complete authorized rule sets on snapshot restore
- **proxy** · validate cached rule payloads before restoring offline feeds
- **proxy** · wait for gateway readiness before the first active probe round
- **proxy** · isolate DNS probe SERVFAIL from node cooldown
- **proxy** · evaluate HTTP probe success on the final response
- **proxy** · reject embedded controls in HTTP response status lines
- **proxy** · defer initial online subscription refresh until gateway readiness
- **proxy** · bound node lists during subscription decoding
- **proxy** · stop pending fallback when the fake address lease expires
- **proxy** · shorten pending dial deadlines on fake lease updates
- **proxy** · preflight node budgets before profile decoding
- **proxy** · align Clash fingerprint handling in parse diagnostics
- **dns** · isolate gateway bootstrap from subscription DNS projections
- **proxy** · correlate silent DNS probes across distinct endpoints
- **proxy** · correlate UDP observers without blocking probe admission
- **dns** · recheck policy before upstream retry and TCP fallback
- **proxy** · resume active probes after the last admitted job across reloads
- **dns** · recognize gateway source addresses across interface changes
- **proxy** · cap HTTP transport tracing to protect subscription hosts
- **proxy** · cap QUIC and resolver tracing and verify nested direct revocation
- **proxy** · require current group revisions for selection and reset
- **proxy** · recover verified dual-stack routes after losing both guard and gateway
- **proxy** · cancel pending domain sniffing on route retirement
- **proxy** · enforce known quota exhaustion despite partial or overflowing usage
- **config** · apply the aggregate size limit only to multi-file configurations
- **proxy** · bound subscription directory lock contention before CAS
- **proxy** · reject stale group revisions before the control queue
- **dns** · limit local CA reads to bounded regular files
- **dns** · honor domain TTL ceilings on stale recovery
- **dns** · apply domain lifetime before recording fresh routing evidence
- **dns** · reject upstream endpoints that point to the LAN listener
- **dns** · retire conflicting address evidence on negative answers
- **proxy** · distinguish unsupported structured feed nodes from malformed documents
- **proxy** · accept horizontal spacing in Quantumult Shadowsocks feeds
- **proxy** · accept explicit h3 for local TUIC and Hysteria2 nodes
- **cli** · require exactly one nonblank operation lookup key
- **cli** · reject blank proxy identifiers and subscription revisions
- **proxy** · preserve uploads when upstream half-closes without a reply
- **proxy** · retry directory sync after snapshot revocation
- **harness** · pass explicit targets to shared rotation client
- **proxy** · keep UDP message size errors out of node health
- **proxy** · classify unsupported VMess datagrams without penalizing nodes
- **proxy** · preserve QUIC datagram size failures through fragmentation and send
- **proxy** · classify oversized stream-framed UDP payloads before writing
- **proxy** · report truncated UDP receives without delivering partial payloads
- **proxy** · keep SOCKS5 nodes healthy on local UDP port exhaustion
- **proxy** · retire bound SOCKS5 UDP on source address withdrawal
- **proxy** · retire bound Shadowsocks UDP on source withdrawal
- **proxy** · stop bound QUIC retransmits after source withdrawal
- **proxy** · reject authenticated QUIC datagrams before enqueue on source withdrawal
- **proxy** · wake pending QUIC receives on source withdrawal
- **proxy** · recheck owned policy routes on live rule and route changes
- **proxy** · finish TCP sniffing on a complete nameless ClientHello
- **proxy** · require IN-class root NS answers for DNS health
- **proxy** · preserve replaced policy objects during guard teardown
- **proxy** · end bound QUIC streams on local address withdrawal without penalizing nodes

### 变更

- **proxy** · release deadline guard before lease validation

### 性能

- **proxy** · avoid repeated scans of exhausted and quarantined fake pools
- **config** · reuse the validated main document for local includes
- **proxy** · merge excluded port intervals and search them by endpoint

### 文档

- **proxy** · map design commitments to acceptance gaps
- **proxy** · explain subscription permissions, storage and refresh
- **proxy** · track health check regressions found in upstream history
- **proxy** · record health probes, geographic rules and member selection
- **proxy** · explain protocol limits and live route controls
- **proxy** · record chain, transport and DNS policy coverage
- **proxy** · track policy enforcement and runtime verification
- **proxy** · verify AnyTLS framing and session lifecycle against upstream
- **proxy** · reconcile coverage with subscription controls and AnyTLS tests
- **proxy** · verify TUIC v5 and Hysteria2 transport requirements
- **proxy** · distinguish release guest coverage from protocol interop
- **proxy** · record offline release gate and DNS follow-up evidence
- **proxy** · distinguish transport fixtures from V2Fly interop
- **proxy** · distinguish release gate from incremental review fixes
- **proxy** · map wire behavior to RFC vectors and upstream specifications
- **proxy** · clarify DNS client isolation and delegated rule fallthrough
- **proxy** · record six protocol reviews and independent test boundaries
- **proxy** · record 43 isolated gateway checks for the audited binary
- **proxy** · record five parallel reviews and adjudicate findings
- **proxy** · capture 45 guest checks and quantified idle recovery evidence
- **proxy** · record independent feed and recovery gate results
- **proxy** · record final relay tuple and idle tunnel verification
- **proxy** · record 52 guest checks after probe readiness fix
- **proxy** · record subscription revision and gateway release checks
- **proxy** · record 69 isolated guest scenarios and release digest
- **proxy** · record 76 guest scenarios for subscription isolation
- **proxy** · record 89 release scenarios and two manual check regressions
- **proxy** · record 98 guest scenarios and reset evidence
- **dns** · record isolated TLS and DNSSEC verification
- **proxy** · record single-binary gateway acceptance
- **proxy** · regenerate configuration reference for port exclusions
- **proxy** · record 109 distinct guest checks for the 9197548 binary
- **proxy** · isolate loopback interop from privileged network tests

### 新增

- **proxy** · retain private subscription snapshots and expose account and profile summaries
- **webui** · display subscription quota, expiry and profile summaries
- **proxy** · delegate local routes to isolated subscription groups and rules
- **proxy** · accept plain HTTP and SOCKS5 nodes from Clash feeds
- **proxy** · publish authorized rule sets and DNS resources on subscription refresh
- **cli** · request authenticated subscription refresh
- **proxy** · measure node latency through configured transports and honor feed capabilities
- **proxy** · restore delegated group selections and compile local geographic data
- **cli** · expose authenticated group selection and reset
- **webui** · manage group selections and trigger subscription refresh
- **proxy** · isolate synthetic IPv4 leases by client and guard restart reuse
- **proxy** · enforce target and relay constraints and classify feed failures
- **proxy** · reload validated routes while existing sessions continue
- **webui** · pause, resume and reload live proxy routes
- **proxy** · negotiate verified TLS, SOCKS4, VLESS and Trojan streams and additional SS ciphers
- **proxy** · compose upstream hops, WebSocket streams and remote datagrams
- **dns** · apply approved subscription defaults after scoped policies
- **proxy** · bound fake address selection and retain leases across reload
- **proxy** · expand subscription nodes and guard direct routes after unavailable process rules
- **proxy** · refresh authorized rule providers on individual schedules
- **proxy** · inspect QUIC Initial names and meter forwarded payload
- **proxy** · opt into account admission and bounded refresh hints
- **webui** · show proxy traffic, account blocks and refresh intervals
- **proxy** · serialize selections with reload and reject stale group edits
- **proxy** · report redacted chain failure stage and hop
- **proxy** · import locally authorized node sources into delegated groups
- **proxy** · evaluate bounded logical subscription rules with unknown operands
- **proxy** · constrain subscription node DNS to locally approved resolvers
- **proxy** · enforce delegated UDP restrictions across nested groups
- **proxy** · stabilize delegated group choices by flow and latency tolerance
- **proxy** · allow bounded DNS evidence fallback for failed UDP groups
- **proxy** · report last TCP termination and transferred payload sizes
- **webui** · show redacted proxy health and termination diagnostics
- **cli** · guard proxy selection and reset with expected revision
- **proxy** · edit local subscriptions with revision checks and atomic replacement
- **proxy** · match bounded domain wildcards in delegated rules
- **proxy** · gate subscription management API and UI on local authorization
- **proxy** · carry TCP streams over bounded multiplexed AnyTLS sessions
- **proxy** · scope AnyTLS padding to sessions and verify Go server interop
- **proxy** · multiplex source-checked AnyTLS UDP v2 with TCP
- **proxy** · add VMess AEAD TCP and UDP with authenticated chunk streams
- **proxy** · support Shadowsocks 2022 with per-association replay protection
- **proxy** · support TUIC v5 over verified QUIC with native datagrams
- **proxy** · authenticate Hysteria 2 over HTTP/3 and relay streams and datagrams
- **proxy** · record flushed TCP payload at session close
- **proxy** · enforce opt-in strict client affinity for local groups
- **proxy** · report dial rejection reasons and verify strict routing in guests
- **proxy** · expose subscription group expansion and default member kinds
- **webui** · show dial failures, flushed bytes and group expansion
- **proxy** · reassemble bounded QUIC Initial fragments before UDP routing
- **proxy** · support HTTPUpgrade for VLESS VMess and Trojan
- **proxy** · carry VLESS VMess and Trojan over single-stream gRPC
- **proxy** · filter GeoSite attributes for routing and authorized DNS
- **proxy** · support VMess ChaCha20-Poly1305 with V2Fly interop
- **proxy** · honor ordered TLS ALPN across local and imported nodes
- **proxy** · distinguish declared DNS settings from local authorization
- **proxy** · support masked and padded VMess chunks
- **proxy** · negotiate MPTCP with explicit subscription authorization
- **proxy** · configure LAN TCX insertion independently of WAN hooks
- **proxy** · retry authorized node resolvers on bound DNS failures
- **proxy** · expose UDP admission and queue drop counters
- **proxy** · distinguish completed refresh attempts from published content revisions
- **proxy** · expose last confirmed persisted subscription revision
- **proxy** · separate candidate publication from snapshot write outcomes
- **webui** · show refresh attempts and persisted subscription versions
- **proxy** · report accepted and rejected entries without partial publication
- **webui** · distinguish rejected subscription counts from active nodes
- **proxy** · support locally gated transport flags on HTTP and SOCKS URIs
- **proxy** · match LAN source ports alongside destination ranges
- **dns** · cap ordinary LAN answer TTLs without extending leases
- **proxy** · isolate dialer endpoint TTLs and invalidate failed resolutions
- **proxy** · report endpoint cache events and discard invalid high-bit TTLs
- **proxy** · expose bounded redacted dial decisions per route generation
- **proxy** · distinguish DNS attribution in redacted decisions
- **webui** · show redacted proxy decisions and cache counters
- **proxy** · export authenticated redacted diagnostics via CLI and API
- **proxy** · check local nodes against configured probe targets
- **proxy** · attribute DNS health borrowing to individual routing decisions
- **proxy** · distinguish unsupported subscription links and plugin names
- **config** · load local proxy fragments with read-only aggregate revisions
- **dns** · apply local response policy before caching and projection
- **dns** · authenticate configured TLS endpoints for LAN and management queries
- **dns** · serve bounded stale addresses only after all upstreams time out
- **dns** · cap address cache lifetimes by longest domain suffix
- **proxy** · subtract destination port sets from ordered local rules
- **proxy** · subtract source and destination IP sets from local routing rules
- **proxy** · exclude source port ranges independently of destination ports
- **proxy** · route UDP by original DSCP and isolate marked sessions
- **proxy** · expose sanitized subscription HTTP failure status
- **proxy** · distinguish direct UDP refusals from SOCKS5 relay errors

### 测试

- **proxy** · inventory six subscription formats without exposing credentials
- **proxy** · verify offline restore and account continuity in KVM
- **proxy** · exercise delegation and direct permissions in the VM gate
- **proxy** · verify member overrides across refresh and restart
- **proxy** · exercise synthetic DNS and transparent return paths in KVM
- **proxy** · keep old tunnels alive across credential rotation
- **proxy** · verify live reload rollback and pause semantics
- **proxy** · distinguish offline refresh failures from cached snapshot data
- **proxy** · verify both hop credentials and suppress fallback leakage
- **proxy** · verify subscription DNS policy across authorized resolvers
- **proxy** · exercise provider rotation independent of feed downloads
- **proxy** · check traffic across reload and identify unsupported UDP hops
- **proxy** · verify account suspension and recovery from WAN observer
- **proxy** · verify node provider authorization and offline restoration
- **proxy** · exercise VLESS streams and datagrams over WebSocket
- **proxy** · prevent revoked provider snapshots from resurfacing offline
- **proxy** · verify logical rule decisions on intercepted traffic
- **proxy** · verify DNS timeout evidence and late UDP replies in KVM
- **proxy** · exercise Trojan over verified TLS and WebSocket
- **proxy** · gate half-close, authorized node DNS and cache write recovery
- **proxy** · gate cold WAN startup, independent refresh and stale downloads
- **proxy** · verify VMess dual-stack streams against V2Fly core
- **proxy** · verify TUIC and Hysteria against independent QUIC servers
- **proxy** · assert no fallback for unauthorized DNS policies
- **proxy** · preserve subscription snapshots on partial ENOSPC writes
- **proxy** · reject corrupt subscription snapshots on offline restart
- **webui** · exercise embedded proxy status against the real gateway
- **proxy** · verify QUIC Initial inspection against RFC 9001 and 9369 packets
- **proxy** · verify RFC 6455 masking and ping within fragmented data
- **proxy** · verify V2Fly KDF vector and document fixed-source UDP scope
- **proxy** · verify Hysteria empty datagram behavior against Go core
- **proxy** · verify persistent guest recovery and UDP flows across two reloads
- **proxy** · verify independent subscription routing during stalled refresh
- **proxy** · verify policy rejection skips dialing and health observations
- **proxy** · isolate late SOCKS datagrams after client tuple reuse
- **proxy** · exercise late packets from the same SOCKS relay socket
- **proxy** · verify SOCKS5 credentials rotate without breaking live streams
- **proxy** · share guest management API without rewriting assertions
- **proxy** · verify upstream socket release across three route generations
- **proxy** · verify persistent Fake IP reservations across abrupt guest restarts
- **proxy** · hold SOCKS control until final DNS delivery and record 49 guest checks
- **proxy** · require V2Fly listener ownership before loopback checks
- **proxy** · verify atomic rollback for either failed provider and unchanged cache
- **proxy** · verify live credential rotation across subscription encoding changes
- **proxy** · verify node provider revocation across three subscription generations
- **proxy** · isolate rule and node grants across four feed generations
- **proxy** · enforce endpoint denial for explicit nodes during cooldown
- **proxy** · require fresh active DNS evidence after a failed probe
- **proxy** · verify TCP and UDP pool rejection and cooldown recovery
- **proxy** · prevent fallback around denied manual selections
- **proxy** · recheck persisted selections against updated endpoint restrictions
- **dns** · reserve a shared loopback port for TCP and UDP fixtures
- **proxy** · capture IPv6 fallback traffic after an IPv4 CONNECT failure
- **proxy** · check resolved IPv6 fallback against local endpoint policy
- **proxy** · revalidate changed AAAA answers before reconnecting
- **proxy** · keep client DNS usable after shared probe SERVFAIL
- **proxy** · reserve shared IPv4 and IPv6 ports before download fallback
- **proxy** · keep independent probe evidence intact on client rejection
- **proxy** · rule out direct retries after SOCKS handshake timeout
- **proxy** · isolate refresh outcomes across revoked generations
- **proxy** · compare restored snapshots independently of refresh attempts
- **proxy** · verify mixed node rejection keeps the live route and cache
- **proxy** · verify target proof and same-name subscription isolation
- **proxy** · verify AnyTLS streams survive credential rotation
- **proxy** · invalidate strict affinity after password-only changes
- **proxy** · cover external saves and UDP authentication across reload
- **proxy** · preserve external edits after initial revision validation
- **proxy** · verify four URI transports in isolated guests
- **proxy** · verify host scope and rejected refresh recovery
- **proxy** · decouple unauthenticated drain fixture from credential rotation
- **proxy** · compare URI and Clash proxy credentials
- **proxy** · verify no traffic on unsupported UDP chains
- **proxy** · verify DNS cache scope and probe progress across reloads
- **proxy** · query persistent fake leases from a separate LAN client
- **proxy** · verify HTTPS handshake errors keep feed hosts private
- **proxy** · verify cross-protocol DNS health and selection replay isolation
- **proxy** · verify WAN boundary and late UDP replies after idle expiry
- **proxy** · return to primary resolver after fallback TTL expires
- **proxy** · expire cached AAAA before asserting fallback address change
- **proxy** · verify manual UDP checks and cancellation on pause or reload
- **proxy** · verify delayed replies and reverse TCP half-close
- **proxy** · verify endpoint cache sharing across health rounds
- **proxy** · verify competing subscription edits and queued permission revocation
- **proxy** · verify one winning selection and matching egress under contention
- **proxy** · distinguish accepted bytes from flush evidence after relay reset
- **proxy** · preserve active routes on conflicting configuration reloads
- **proxy** · verify default behavior, references and affinity limits
- **config** · verify aggregate include size, write modes and hard links
- **dns** · restrict response retries to live authorized routes
- **dns** · verify management TLS resolution and certificate rejection
- **dns** · verify TLS proof traffic, CA rejection and handshake deadlines
- **proxy** · prove candidate release and live SOCKS stream survival across refresh
- **proxy** · preserve late replies through chained and TLS CONNECT
- **proxy** · verify dual-stack CONNECT targets and VLESS identity rotation
- **proxy** · cover sparse port sets and retain only merged intervals
- **proxy** · preserve local port lists across managed feed edits
- **proxy** · preserve port exclusions when editing expanded configurations
- **proxy** · specify decoded name conflicts and provider merge order
- **proxy** · verify six independent health lanes across route refresh
- **proxy** · verify snapshot retention on decoded name collisions
- **proxy** · isolate dual-stack fallback across six traffic classes
- **proxy** · verify stable Fake IP leases and bypass after cold boot
- **proxy** · verify Fake IP TCP and UDP delivery after abrupt power loss
- **proxy** · reject pre-crash Fake IP mappings after same-name resolution
- **proxy** · cover dual-stack targets across subscription credential rotation
- **proxy** · verify credential rotation through IPv6 nodes
- **proxy** · compare Shadowsocks node settings across six feed formats
- **proxy** · distinguish truncated transport responses from refusal and oversized headers
- **proxy** · exercise dual-stack TUIC targets against sing-quic
- **proxy** · exchange consecutive UDP payloads over dual-stack TUIC
- **proxy** · verify AnyTLS multiplexing over IPv4 and IPv6 loopback nodes
- **proxy** · exercise Hysteria2 over both loopback address families
- **proxy** · verify TUIC over both node families with a loopback-only fixture
- **proxy** · verify HTTP rate limit reporting and recovery over loopback
- **proxy** · verify subscription HTTP failures preserve active relay in KVM
- **proxy** · distinguish resource failures from feed HTTP status
- **proxy** · recover persisted subscriptions after rate limits and abrupt shutdown
- **proxy** · isolate HTTP failure status across parallel feeds
- **proxy** · keep HTTP failure details out of diagnostic exports and logs
- **proxy** · verify reset after upload flush does not replay data
- **proxy** · cover reverse SOCKS4 shutdown and dual-stack VLESS late replies
- **proxy** · preserve dual-stack VLESS uploads after upstream EOF
- **proxy** · keep two-hop CONNECT uploads open after origin EOF
- **proxy** · distinguish HTTPS half-close from a truncated TLS stream
- **proxy** · reject truncated VLESS responses without replaying uploads
- **proxy** · verify shutdown releases a half-closed flow on a retained path
- **proxy** · preserve half-closed uploads across policy reload
- **proxy** · verify late TCP health reports cannot reverse newer routing decisions
- **proxy** · verify feed publication cancels pending probes without failure
- **proxy** · preserve in-flight probes when feed updates are rejected
- **proxy** · enforce IPv4 fallback limits after IPv6 primary failure
- **proxy** · recheck IPv4 endpoint constraints after fallback DNS changes
- **proxy** · reject revoked snapshots across offline cold boots
- **proxy** · prevent revoked group selections from returning after resubscription
- **proxy** · preserve selected egress across offline cold boot
- **proxy** · exercise VMess AEAD over both loopback node families
- **proxy** · verify repeated 1232-byte datagrams across VMess and AnyTLS
- **proxy** · verify SOCKS5 relay tuples at the smaller WAN MTU boundary
- **proxy** · capture unfragmented datagrams across live WAN MTU changes
- **proxy** · verify zero-byte UDP delivery and accounting on both WANs
- **proxy** · retain SOCKS5 control channel until the final reply arrives
- **proxy** · contrast VMess local UDP limits with broken tunnel health
- **proxy** · verify QUIC UDP recovery after short receives
- **proxy** · verify ICMPv6 relay refusal and cross-family cooldown isolation
- **proxy** · separate relay family from UDP health destination family
- **proxy** · isolate DNS and ordinary UDP after relay port refusals
- **proxy** · gate DNS health borrowing after UDP relay refusals
- **proxy** · withdraw borrowed UDP routes on DNS sample invalidation
- **proxy** · pin DNS sample expiry and inheritance to dial identity
- **proxy** · discard old DNS samples on reload without active probes
- **proxy** · isolate late TCP failures across subscription password rotation
- **proxy** · track UDP relay ownership and late failure order across rotation
- **proxy** · distinguish UDP handshake retirement from feed-only refresh
- **proxy** · pin UDP admission boundaries across address policy reload
- **proxy** · verify atomic UDP queue retirement on DSCP reload
- **proxy** · verify shared UDP capacity and cross-family slot recovery
- **proxy** · preserve DNS samples during local UDP port pressure
- **proxy** · verify SS2022 session renewal and stale reply rejection after WAN renumbering
- **proxy** · exercise authenticated QUIC UDP over real guest address withdrawal
- **proxy** · cover dual-stack VLAN ingress and fragmented UDP drop boundaries
- **proxy** · distinguish marked local sockets from dual-stack LAN ingress
- **proxy** · distinguish outer names from unique and ambiguous DNS evidence
- **proxy** · verify Shadowsocks UDP key rotation across live sessions
- **proxy** · verify Shadowsocks stream framing across live credential rotation
- **proxy** · exercise simultaneous SS2022 TCP and UDP key rotation
- **proxy** · verify HTTP probe outcomes against live fallback choices
- **proxy** · separate routed IPv6 WAN ingress from LAN capture
## [0.6.1]

### 修复

- **proxy** · identify loimi when fetching subscriptions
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
- **webui** · drag loimi between TCX instances per interface and direction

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
