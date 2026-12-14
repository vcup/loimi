#[inline(always)]
pub fn listener(state: u32) -> bool {
    const TCP_LISTEN: u32 = 10;
    state == TCP_LISTEN
}

// Preserve routing marks for ICMPv6 (including Packet Too Big). Never let
// an option chain hide TCP/UDP or a fragment from the capture policy.
#[inline(always)]
pub fn icmpv6_after_options(
    mut next: u8,
    load: impl Fn(usize) -> Result<[u8; 2], i64>,
) -> Result<bool, i64> {
    let mut offset = 14 + 40;
    // Hop-by-hop, destination, routing, final destination options.
    for _ in 0..4 {
        if !matches!(next, 0 | 43 | 60) {
            break;
        }
        let [protocol, units] = load(offset)?;
        offset += (usize::from(units) + 1) * 8;
        next = protocol;
    }
    Ok(next == 58)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_listener_can_receive_fallback() {
        for state in 0..=13 {
            assert_eq!(listener(state), state == 10);
        }
    }

    #[test]
    fn options_preserve_icmpv6_only() {
        for protocol in [6, 17, 44, 58] {
            let read = |offset| match offset {
                54 => Ok([60, 1]),
                70 => Ok([protocol, 0]),
                _ => Err(-1),
            };
            assert_eq!(icmpv6_after_options(0, read), Ok(protocol == 58));
        }
        assert_eq!(icmpv6_after_options(60, |_| Err(-1)), Err(-1));
        assert_eq!(icmpv6_after_options(44, |_| Ok([58, 0])), Ok(false));
        assert_eq!(icmpv6_after_options(0, |_| Ok([60, 0])), Ok(false));
    }
}
