// SPDX-License-Identifier: GPL-2.0
// WAN tc pair. Map addresses and ports are in wire order.
#include <linux/bpf.h>
#include <linux/ip.h>
#include <linux/pkt_cls.h>
#include <bpf/bpf_helpers.h>
#include <bpf/bpf_endian.h>

struct config { __u32 network, mask, public_ip, l2; };
struct {
    __uint(type, BPF_MAP_TYPE_ARRAY);
    __uint(max_entries, 1);
    __type(key, __u32);
    __type(value, struct config);
} settings SEC(".maps");

struct tuple {
    __u32 local, peer;
    __u16 port, peer_port;
    __u32 proto;
};
struct binding { struct tuple inside; __u64 expires; };
#define TABLE(name, value_type) struct { \
    __uint(type, BPF_MAP_TYPE_LRU_HASH); \
    __uint(max_entries, 65536); \
    __type(key, struct tuple); \
    __type(value, value_type); \
} name SEC(".maps")
TABLE(forward, __u16);
TABLE(reverse, struct binding);

struct fragment { __u32 addr; __u64 expires; };
TABLE(fragments, struct fragment);

// Errors quote the opposite direction. Never create or refresh state from a quote.
static __always_inline int error_packet(struct __sk_buff *skb, __u32 base,
    __u32 icmp, __u32 end, __u32 local, __u32 public_ip, int inbound)
{
    __u32 inner = icmp + 8;
    struct iphdr ip;
    if (bpf_skb_load_bytes(skb, inner, &ip, sizeof(ip)) || ip.version != 4 ||
        ip.ihl < 5 || (ip.frag_off & bpf_htons(0x1fff)) ||
        (inbound ? ip.saddr : ip.daddr) != local) return TC_ACT_SHOT;
    __u32 data = inner + ip.ihl * 4;
    __u16 words[4];
    int echo = ip.protocol == 1, udp = ip.protocol == 17;
    if (data + 8 > end || bpf_skb_load_bytes(skb, data, words, 8) ||
        (!echo && !udp && ip.protocol != 6) ||
        (echo && words[0] != bpf_htons(inbound ? 0x800 : 0))) return TC_ACT_SHOT;
    struct tuple key = {local, inbound ? ip.daddr : ip.saddr,
        words[echo ? 2 : !inbound], echo ? 0 : words[inbound], ip.protocol};
    struct tuple wire = key;
    if (!inbound) {
        __u16 *mapped = bpf_map_lookup_elem(&forward, &key);
        if (!mapped) return TC_ACT_SHOT;
        wire.local = public_ip;
        wire.port = *mapped;
    }
    struct binding *b = bpf_map_lookup_elem(&reverse, &wire);
    if (!b || b->expires <= bpf_ktime_get_ns()) return inbound ? TC_ACT_UNSPEC : TC_ACT_SHOT;
    __u16 *active = bpf_map_lookup_elem(&forward, &b->inside);
    if (!active || *active != wire.port || (!inbound &&
        (b->inside.local != local || b->inside.port != key.port))) return TC_ACT_SHOT;
    __u32 addr = inbound ? b->inside.local : public_ip;
    __u16 port = inbound ? b->inside.port : wire.port;
    // The quoted IP address and IP checksum deltas cancel. Account for
    // the port and any transport checksum actually present in the quote.
    __u32 check = data + (echo ? 2 : udp ? 6 : 16);
    if (check + 2 <= end) {
        __u16 before, after;
        if (bpf_skb_load_bytes(skb, check, &before, 2)) return TC_ACT_SHOT;
        if (!udp || before) {
            if ((!echo && bpf_l3_csum_replace(skb, check, local, addr, 4)) ||
                bpf_l3_csum_replace(skb, check, key.port, port, 2) ||
                bpf_skb_load_bytes(skb, check, &after, 2)) return TC_ACT_SHOT;
            if (udp && !after) {
                after = 0xffff;
                if (bpf_skb_store_bytes(skb, check, &after, 2, 0)) return TC_ACT_SHOT;
            }
            if (bpf_l4_csum_replace(skb, icmp + 2, before, after, 2)) return TC_ACT_SHOT;
        }
    }
    if (bpf_l4_csum_replace(skb, icmp + 2, key.port, port, 2) ||
        bpf_l3_csum_replace(skb, inner + 10, local, addr, 4) ||
        bpf_l3_csum_replace(skb, base + 10, local, addr, 4) ||
        bpf_skb_store_bytes(skb, inner + (inbound ? 12 : 16), &addr, 4, 0) ||
        bpf_skb_store_bytes(skb, data + (echo ? 4 : !inbound * 2), &port, 2, 0) ||
        bpf_skb_store_bytes(skb, base + (inbound ? 16 : 12), &addr, 4, BPF_F_INVALIDATE_HASH))
        return TC_ACT_SHOT;
    return TC_ACT_UNSPEC;
}

static __always_inline int refresh(struct binding *b, __u64 now, __u64 expiry)
{
    __u64 deadline = b->expires;
    if (deadline <= now) return 0;
    if (deadline >= expiry) return 1;
    return __sync_val_compare_and_swap(&b->expires, deadline, expiry) > now;
}

static __always_inline int translate(struct __sk_buff *skb, int inbound)
{
    __u32 zero = 0;
    struct config *cfg = bpf_map_lookup_elem(&settings, &zero);
    if (!cfg || skb->protocol != bpf_htons(0x0800)) return TC_ACT_UNSPEC;
    __u32 base = cfg->l2;
    struct iphdr ip;
    if (bpf_skb_load_bytes(skb, base, &ip, sizeof(ip)) || ip.version != 4 || ip.ihl < 5)
        return TC_ACT_SHOT;
    if (inbound ? ip.daddr != cfg->public_ip :
        (!skb->ingress_ifindex || (ip.saddr & cfg->mask) != cfg->network))
        return TC_ACT_UNSPEC;
    __u32 end = base + bpf_ntohs(ip.tot_len);
    __u32 transport = base + ip.ihl * 4;
    __u32 local = inbound ? ip.daddr : ip.saddr;
    __u16 frag = bpf_ntohs(ip.frag_off);
    if (end > skb->len || end <= transport || ((frag & 0x2000) && ((end - transport) & 7)))
        return TC_ACT_SHOT;
    // The receiver reassembles by wire address pair, protocol and ID. Two
    // LAN hosts can choose the same ID, so reserve the translated tuple.
    struct tuple id = {inbound ? ip.saddr : cfg->public_ip, ip.daddr, ip.id, inbound, ip.protocol};
    __u64 now = bpf_ktime_get_ns();
    if (frag & 0x1fff) {
        struct fragment *saved = bpf_map_lookup_elem(&fragments, &id);
        if (!saved || saved->expires <= now || (ip.protocol == 6 && (frag & 0x1fff) < 3))
            return TC_ACT_SHOT;
        __u32 owner = saved->addr;
        if (!owner || (!inbound && owner != local)) return TC_ACT_SHOT;
        __u32 target = inbound ? owner : cfg->public_ip;
        if (bpf_l3_csum_replace(skb, base + 10, local, target, 4) ||
            bpf_skb_store_bytes(skb, base + (inbound ? 16 : 12), &target, 4, BPF_F_INVALIDATE_HASH))
            return TC_ACT_SHOT;
        return TC_ACT_UNSPEC;
    }
    if (transport + (ip.protocol == 6 ? 20 : 8) > end) return TC_ACT_SHOT;
    int echo = ip.protocol == 1, udp = ip.protocol == 17;
    if (!echo && !udp && ip.protocol != 6) return inbound ? TC_ACT_UNSPEC : TC_ACT_SHOT;

    __u16 words[10] = {};
    if (bpf_skb_load_bytes(skb, transport, words, ip.protocol == 6 ? 20 : 8))
        return TC_ACT_SHOT;
    __u8 type = bpf_ntohs(words[0]) >> 8;
    if (udp) {
        __u32 len = bpf_ntohs(words[2]);
        if (len < 8 || ((frag & 0x2000) ? len <= end - transport : len > end - transport))
            return TC_ACT_SHOT;
    } else if (!echo) {
        __u32 header = (bpf_ntohs(words[6]) >> 12) * 4;
        if (header < 20 || transport + header > end) return TC_ACT_SHOT;
    }
    if (echo && (type == 3 || type == 11 || type == 12)) {
        if (frag & 0x2000) return TC_ACT_SHOT;
        return error_packet(skb, base, transport, end, local, cfg->public_ip, inbound);
    }
    if (echo && words[0] != bpf_htons(inbound ? 0 : 0x800))
        return inbound ? TC_ACT_UNSPEC : TC_ACT_SHOT;
    struct tuple key = { inbound ? ip.daddr : ip.saddr, inbound ? ip.saddr : ip.daddr,
        words[echo ? 2 : inbound], echo ? 0 : words[!inbound], ip.protocol };

    __u64 expiry = now + (echo ? 30 : udp ? 120 : 7200) * 1000000000ULL;
    __u32 addr = cfg->public_ip;
    __u16 port = 0;
    if (inbound) {
        struct binding *b = bpf_map_lookup_elem(&reverse, &key);
        if (!b || b->expires <= now) return TC_ACT_UNSPEC;
        __u16 *active = bpf_map_lookup_elem(&forward, &b->inside);
        if (!active || *active != key.port) return TC_ACT_SHOT;
        if (!refresh(b, now, expiry)) return TC_ACT_SHOT;
        addr = b->inside.local;
        port = b->inside.port;
    } else {
        struct tuple wire = key;
        wire.local = addr;
        __u16 *cached = bpf_map_lookup_elem(&forward, &key);
        if (cached) {
            wire.port = *cached;
            struct binding *b = bpf_map_lookup_elem(&reverse, &wire);
            if (b && b->inside.local == key.local && b->inside.port == key.port && b->expires > now) {
                if (!refresh(b, now, expiry)) return TC_ACT_SHOT;
                port = wire.port;
            } else {
                bpf_map_delete_elem(&forward, &key);
            }
        }
        if (!port) {
            struct binding fresh = {key, expiry};
            // Reserve above the default Linux ephemeral range.
            for (int i = 0; i < 32; i++) {
                wire.port = bpf_htons(61000 + bpf_get_prandom_u32() % 4536);
                struct binding *old = bpf_map_lookup_elem(&reverse, &wire);
                if (old) {
                    // Only one allocator may retire this expired reservation.
                    __u64 deadline = old->expires;
                    if (!deadline || deadline > now ||
                        __sync_val_compare_and_swap(&old->expires, deadline, 0) != deadline)
                        continue;
                    bpf_map_delete_elem(&reverse, &wire);
                }
                if (!bpf_map_update_elem(&reverse, &wire, &fresh, BPF_NOEXIST)) {
                    if (bpf_map_update_elem(&forward, &key, &wire.port, BPF_NOEXIST)) {
                        bpf_map_delete_elem(&reverse, &wire);
                        return TC_ACT_SHOT;
                    }
                    port = wire.port;
                    break;
                }
            }
            if (!port) return TC_ACT_SHOT;
        }
    }
    if (frag & 0x2000) {
        struct fragment *prior = bpf_map_lookup_elem(&fragments, &id);
        if (prior) {
            __u64 deadline = prior->expires;
            if (deadline > now) {
                // Tails from the same source have no ports to distinguish streams.
                if (inbound || prior->addr == local) prior->addr = 0;
                return TC_ACT_SHOT;
            }
            if (!deadline || __sync_val_compare_and_swap(&prior->expires, deadline, 0) != deadline)
                return TC_ACT_SHOT;
            bpf_map_delete_elem(&fragments, &id);
        }
        struct fragment save = {inbound ? addr : local, now + 15000000000ULL};
        if (bpf_map_update_elem(&fragments, &id, &save, BPF_NOEXIST))
            return TC_ACT_SHOT;
    }
    __u32 check = transport + (echo ? 2 : udp ? 6 : 16);
    __u64 flags = udp ? BPF_F_MARK_MANGLED_0 : 0;
    if (bpf_l3_csum_replace(skb, base + 10, key.local, addr, 4) ||
        (!echo && bpf_l4_csum_replace(skb, check, key.local, addr, 4 | BPF_F_PSEUDO_HDR | flags)) ||
        bpf_l4_csum_replace(skb, check, key.port, port, 2 | flags) ||
        bpf_skb_store_bytes(skb, base + (inbound ? 16 : 12), &addr, 4, BPF_F_INVALIDATE_HASH) ||
        bpf_skb_store_bytes(skb, transport + (echo ? 4 : inbound * 2), &port, 2, 0))
        return TC_ACT_SHOT;
    return TC_ACT_UNSPEC;
}

SEC("tc") int ownct_in(struct __sk_buff *skb) { return translate(skb, 1); }
SEC("tc") int ownct_out(struct __sk_buff *skb) { return translate(skb, 0); }
char LICENSE[] SEC("license") = "GPL";

// Routed IPv6 uses independent maps so PD changes invalidate every old flow.
struct {
    __uint(type, BPF_MAP_TYPE_ARRAY);
    __uint(max_entries, 1);
    __type(key, __u32);
    __type(value, struct config); // first two words are the LAN /64
} settings6 SEC(".maps");

struct addr6 { __u32 w[4]; };
struct header6 {
    __u32 version;
    __u16 len;
    __u8 proto, hops;
    struct addr6 src, dst;
};
struct flow6 {
    struct addr6 local, peer;
    __u16 port, remote;
    __u32 proto;
};
struct {
    __uint(type, BPF_MAP_TYPE_LRU_HASH);
    __uint(max_entries, 65536);
    __type(key, struct flow6);
    __type(value, __u64);
} flows6 SEC(".maps");

static __always_inline int policy6(struct __sk_buff *skb, int inbound)
{
    if (skb->protocol != bpf_htons(0x86dd)) return TC_ACT_UNSPEC;
    __u32 zero = 0;
    struct config *cfg = bpf_map_lookup_elem(&settings6, &zero);
    if (!cfg) return TC_ACT_SHOT;
    __u32 base = cfg->l2;
    struct header6 ip;
    if (bpf_skb_load_bytes(skb, base, &ip, sizeof(ip)) ||
        (bpf_ntohl(ip.version) >> 28) != 6) return TC_ACT_SHOT;
    __u32 dest = bpf_ntohl(ip.dst.w[0]);
    // Keep link-local RA, ND, MLD and DHCPv6 on the WAN link.
    if ((dest >> 22) == 0x3fa || (dest & 0xff0f0000) == 0xff020000)
        return TC_ACT_UNSPEC;
    __u32 off = base + sizeof(ip), end = off + bpf_ntohs(ip.len);
    __u16 words[4];
    if (end > skb->len || off + 8 > end || bpf_skb_load_bytes(skb, off, words, 8))
        return TC_ACT_SHOT;
    int delegated = ip.dst.w[0] == cfg->network && ip.dst.w[1] == cfg->mask;
    if (inbound && !delegated && ip.proto == 58 && ip.hops == 255 &&
        (words[0] == bpf_htons(135 << 8) || words[0] == bpf_htons(136 << 8)))
        return TC_ACT_UNSPEC;
    if (!inbound && skb->ingress_ifindex &&
        (!(cfg->network | cfg->mask) || ip.src.w[0] != cfg->network || ip.src.w[1] != cfg->mask)) return TC_ACT_SHOT;

    // ICMPv6 errors must quote a tracked outbound packet to this recipient.
    int quote = inbound && ip.proto == 58 && (bpf_ntohs(words[0]) >> 8) >= 1 &&
                (bpf_ntohs(words[0]) >> 8) <= 4;
    if (quote) {
        struct addr6 recipient = ip.dst;
        off += 8;
        if (off + sizeof(ip) + 8 > end || bpf_skb_load_bytes(skb, off, &ip, sizeof(ip)) ||
            (bpf_ntohl(ip.version) >> 28) != 6 ||
            __builtin_memcmp(&recipient, &ip.src, sizeof(recipient))) return TC_ACT_SHOT;
        off += sizeof(ip);
        if (bpf_skb_load_bytes(skb, off, words, 8)) return TC_ACT_SHOT;
    }
    int reply = inbound && !quote;
    struct flow6 key = { .local = reply ? ip.dst : ip.src, .peer = reply ? ip.src : ip.dst,
                         .port = words[reply], .remote = words[!reply], .proto = ip.proto };
    __u64 ttl = 60000000000ULL;
    __u8 flags = 0;
    if (ip.proto == 58) {
        if (words[0] != bpf_htons(reply ? 0x8100 : 0x8000)) return TC_ACT_SHOT;
        key.port = words[2];
        key.remote = words[3];
        ttl = 10000000000ULL;
    } else if (ip.proto == 6 && !quote) {
        if (off + 20 > end || bpf_skb_load_bytes(skb, off + 13, &flags, 1)) return TC_ACT_SHOT;
        if (reply && !(flags & (16 | 4))) return TC_ACT_SHOT;
        if (!(flags & 7)) ttl = 300000000000ULL;
    } else if (ip.proto != 17 && ip.proto != 6) {
        // No extension chains, fragments or unsupported transports.
        return TC_ACT_SHOT;
    }
    __u64 now = bpf_ktime_get_ns();
    __u64 *expiry = bpf_map_lookup_elem(&flows6, &key);
    if (inbound || (ip.proto == 6 && (flags & 23) != 2)) {
        if (!expiry || *expiry <= now) return TC_ACT_SHOT;
    }
    if (quote) return TC_ACT_UNSPEC;
    if ((reply && ip.proto == 58) || (flags & 4))
        bpf_map_delete_elem(&flows6, &key);
    else if (!inbound) {
        __u64 deadline = now + ttl;
        if (bpf_map_update_elem(&flows6, &key, &deadline, BPF_ANY)) return TC_ACT_SHOT;
    }
    return TC_ACT_UNSPEC;
}

SEC("tc") int ownct6_in(struct __sk_buff *skb) { return policy6(skb, 1); }
SEC("tc") int ownct6_out(struct __sk_buff *skb) { return policy6(skb, 0); }
