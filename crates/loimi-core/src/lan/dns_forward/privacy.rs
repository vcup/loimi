use std::borrow::Cow;

/// Called after validation of the question and optional single OPT record.
pub(super) fn sanitize(query: &[u8]) -> Result<Cow<'_, [u8]>, ()> {
    let end = super::response_question_end(query).ok_or(())?;
    // Do not forward unparsed sections or trailing data as a plain question.
    match query.get(6..12) {
        Some([0, 0, 0, 0, 0, 0]) if end == query.len() => return Ok(Cow::Borrowed(query)),
        Some([0, 0, 0, 0, 0, 1]) if query.get(end..end + 3) == Some(&[0, 0, 41]) => (),
        _ => return Err(()),
    }
    let start = end + super::OPT_RECORD_LEN;
    let mut options = query.get(start..).ok_or(())?;
    if options.len() != usize::from(u16::from_be_bytes([query[start - 2], query[start - 1]])) {
        return Err(());
    }
    let mut output = None;
    while !options.is_empty() {
        let [a, b, c, d, ..] = *options else {
            return Err(());
        };
        let size = 4 + usize::from(u16::from_be_bytes([c, d]));
        let (option, rest) = options.split_at_checked(size).ok_or(())?;
        match u16::from_be_bytes([a, b]) {
            8 | 10 => {
                // Client subnet and DNS cookies identify the client.
                output.get_or_insert_with(|| query[..query.len() - options.len()].to_vec());
            }
            _ => {
                if let Some(packet) = &mut output {
                    packet.extend_from_slice(option);
                }
            }
        }
        options = rest;
    }
    let Some(mut packet) = output else {
        return Ok(Cow::Borrowed(query));
    };
    let length = u16::try_from(packet.len() - start).map_err(|_| ())?;
    packet[start - 2..start].copy_from_slice(&length.to_be_bytes());
    Ok(Cow::Owned(packet))
}

#[cfg(test)]
mod tests {
    use super::*;
    const ECS: &[u8] = &[0, 8, 0, 4, 0, 1, 0, 0];
    const COOKIE: &[u8] = &[0, 10, 0, 8, 1, 2, 3, 4, 5, 6, 7, 8];
    const OTHER: &[u8] = &[0xff, 0xfe, 0, 2, 0, 8];
    const NSID: &[u8] = &[0, 3, 0, 0];

    fn query(options: &[u8]) -> Vec<u8> {
        let mut q = vec![1, 2, 1, 0, 0, 1, 0, 0, 0, 0, 0, 1, 1, 65, 0, 0, 1, 0, 1];
        q.extend_from_slice(&[0, 0, 41, 4, 208, 0, 0, 128, 0]);
        q.extend_from_slice(&(options.len() as u16).to_be_bytes());
        q.extend_from_slice(options);
        q
    }

    #[test]
    fn borrows_unchanged_packets() {
        let mut plain = query(&[]);
        plain.truncate(19);
        plain[11] = 0;
        for q in [plain, query(&[]), query(OTHER)] {
            assert!(matches!(sanitize(&q), Ok(Cow::Borrowed(bytes)) if bytes == q));
        }
    }

    #[test]
    fn strips_every_identifier_preserving_do_and_option_order() {
        let q = query(&[OTHER, ECS, COOKIE, NSID, ECS].concat());
        assert_eq!(sanitize(&q).unwrap(), query(&[OTHER, NSID].concat()));
        assert_eq!(sanitize(&query(COOKIE)).unwrap(), query(&[]));
    }

    #[test]
    fn rejects_truncated_headers_and_values_even_after_removal() {
        for end in 1..COOKIE.len() {
            assert!(sanitize(&query(&[ECS, &COOKIE[..end]].concat())).is_err());
        }
        assert!(sanitize(&query(&[0, 3, 255, 255])).is_err());
    }
}
