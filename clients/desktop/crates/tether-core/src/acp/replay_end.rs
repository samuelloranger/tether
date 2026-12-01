//! The holder's replay-end header: a first line before any log byte, `{"_tether":{"replayEnd":N}}`,
//! naming the log size the replay runs up to. It is not part of the log, so it is stripped before
//! offsets are counted. A holder that predates it never sends one.

use std::borrow::Cow;

const PREFIX: &[u8] = br#"{"_tether":{"replayEnd":"#;
const SUFFIX: &[u8] = b"}}\n";
/// Longest header: the prefix, a 20-digit size and the suffix.
const MAX_HEADER: usize = PREFIX.len() + 20 + SUFFIX.len();

#[derive(Debug, Clone, Default)]
pub struct ReplayEndScan {
    /// Bytes held back while they might still turn out to be the header; None once decided.
    held: Option<Vec<u8>>,
    decided: bool,
    end: Option<usize>,
}

impl ReplayEndScan {
    /// The log size the replay runs up to, once the holder has said.
    pub fn end(&self) -> Option<usize> {
        self.end
    }

    /// Returns the log bytes in `data`: the header, if this is where it sits, is taken out. Bytes
    /// that might still be a header wait here until the next chunk decides.
    pub fn strip<'a>(&mut self, data: &'a [u8]) -> Cow<'a, [u8]> {
        if self.decided {
            return Cow::Borrowed(data);
        }
        let mut buf = self.held.take().unwrap_or_default();
        buf.extend_from_slice(data);
        let check = buf.len().min(PREFIX.len());
        if buf[..check] != PREFIX[..check] {
            self.decided = true;
            return Cow::Owned(buf);
        }
        let Some(newline) = buf.iter().position(|&b| b == b'\n') else {
            if buf.len() > MAX_HEADER {
                self.decided = true;
                return Cow::Owned(buf);
            }
            self.held = Some(buf);
            return Cow::Borrowed(&[]);
        };
        self.decided = true;
        let line = &buf[..=newline];
        let size = line
            .strip_prefix(PREFIX)
            .and_then(|rest| rest.strip_suffix(SUFFIX))
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| digits.parse::<usize>().ok());
        match size {
            Some(size) => {
                self.end = Some(size);
                Cow::Owned(buf[newline + 1..].to_vec())
            }
            None => Cow::Owned(buf),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "{\"_tether\":{\"replayEnd\":42}}\n";

    #[test]
    fn the_header_is_taken_out_and_names_the_size() {
        let mut scan = ReplayEndScan::default();
        let data = format!("{HEADER}abc\n");
        let rest = scan.strip(data.as_bytes());
        assert_eq!(&*rest, b"abc\n");
        assert_eq!(scan.end(), Some(42));
        assert_eq!(&*scan.strip(b"def"), b"def");
    }

    #[test]
    fn a_header_cut_at_any_byte_is_still_found() {
        let whole = format!("{HEADER}tail");
        for cut in 1..HEADER.len() {
            let mut scan = ReplayEndScan::default();
            let mut got = scan.strip(&whole.as_bytes()[..cut]).into_owned();
            got.extend_from_slice(&scan.strip(&whole.as_bytes()[cut..]));
            assert_eq!(got, b"tail", "cut at {cut}");
            assert_eq!(scan.end(), Some(42));
        }
    }

    #[test]
    fn a_stream_without_one_passes_through_untouched() {
        let mut scan = ReplayEndScan::default();
        assert_eq!(
            &*scan.strip(b"{\"jsonrpc\":\"2.0\"}\n"),
            b"{\"jsonrpc\":\"2.0\"}\n"
        );
        assert_eq!(scan.end(), None);
    }

    #[test]
    fn a_first_chunk_that_only_starts_like_the_header_is_released_when_it_diverges() {
        let mut scan = ReplayEndScan::default();
        assert!(scan.strip(b"{\"_tether\":").is_empty());
        assert_eq!(&*scan.strip(b"{\"x\":1}\n"), b"{\"_tether\":{\"x\":1}\n");
        assert_eq!(scan.end(), None);
    }

    #[test]
    fn a_malformed_size_is_not_a_header() {
        let mut scan = ReplayEndScan::default();
        let line = "{\"_tether\":{\"replayEnd\":x}}\n";
        assert_eq!(&*scan.strip(line.as_bytes()), line.as_bytes());
        assert_eq!(scan.end(), None);
    }
}
