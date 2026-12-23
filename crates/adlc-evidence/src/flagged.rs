pub use adlc_base::crlf_checkout;

#[cfg(test)]
mod tests {
    use adlc_base::crlf_checkout;

    #[test]
    fn crlf_checkout_accepts_only_lf_to_crlf_of_a_blob_without_cr() {
        assert!(crlf_checkout(b"a\nb\n", b"a\r\nb\r\n"));
        assert!(crlf_checkout(b"a\nb", b"a\r\nb"));
        assert!(!crlf_checkout(b"a\nb\r\n", b"a\r\nb\r\n"));
        assert!(!crlf_checkout(b"a\r\n", b"a\r\n"));
        assert!(!crlf_checkout(b"a\rb\n", b"a\rb\r\n"));
        assert!(!crlf_checkout(b"a\nb\n", b"a\r\nc\r\n"));
    }
}
