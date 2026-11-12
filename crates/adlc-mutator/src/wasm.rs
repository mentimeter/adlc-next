//! Read only the module boundary. The runtime validates the complete module.
use crate::MutatorError;
struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], MutatorError> {
        if n > self.0.len() {
            return Err(MutatorError::new("Truncated module section."));
        }
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        Ok(head)
    }
    fn byte(&mut self) -> Result<u8, MutatorError> {
        Ok(self.take(1)?[0])
    }
    fn number(&mut self) -> Result<usize, MutatorError> {
        let mut n = 0u32;
        for shift in (0..35).step_by(7) {
            let b = self.byte()?;
            if shift == 28 && b > 15 {
                return Err(MutatorError::new("Invalid module integer."));
            }
            n |= u32::from(b & 127) << shift;
            if b & 128 == 0 {
                return Ok(n as usize);
            }
        }
        Err(MutatorError::new("Invalid module integer."))
    }
    fn text(&mut self) -> Result<&'a str, MutatorError> {
        let n = self.number()?;
        std::str::from_utf8(self.take(n)?)
            .map_err(|_| MutatorError::new("Module name is not UTF-8."))
    }
    fn limits(&mut self) -> Result<(), MutatorError> {
        let flags = self.number()?;
        self.number()?;
        if flags & 1 != 0 {
            self.number()?;
        }
        Ok(())
    }
}
pub fn inspect(bytes: &[u8]) -> Result<String, MutatorError> {
    let mut reader = Reader(bytes);
    if reader.take(8)? != b"\0asm\x01\0\0\0" {
        return Err(MutatorError::new("Invalid module header."));
    }
    let mut languages = Vec::new();
    while !reader.0.is_empty() {
        let section = reader.byte()?;
        let len = reader.number()?;
        let mut contents = Reader(reader.take(len)?);
        if section == 2 {
            for _ in 0..contents.number()? {
                let module = contents.text()?;
                let name = contents.text()?;
                if !["env", "GOT.mem", "GOT.func"].contains(&module)
                    || [
                        "fd_", "path_", "sock_", "environ_", "clock_", "random_", "poll_",
                    ]
                    .iter()
                    .any(|p| name.starts_with(p))
                {
                    return Err(MutatorError::new(format!(
                        "invalid import '{module}.{name}': the sandbox has no ambient access."
                    )));
                }
                match contents.byte()? {
                    0 => {
                        contents.number()?;
                    }
                    1 => {
                        contents.byte()?;
                        contents.limits()?;
                    }
                    2 => contents.limits()?,
                    3 => {
                        contents.take(2)?;
                    }
                    4 => {
                        contents.byte()?;
                        contents.number()?;
                    }
                    _ => return Err(MutatorError::new("Unknown module import kind.")),
                }
            }
        } else if section == 7 {
            for _ in 0..contents.number()? {
                let name = contents.text()?;
                let kind = contents.byte()?;
                contents.number()?;
                if kind == 0
                    && let Some(name) = name.strip_prefix("tree_sitter_")
                    && !name.contains("_external_scanner_")
                {
                    languages.push(name.to_string());
                }
            }
        }
    }
    if languages.len() != 1 {
        return Err(MutatorError::new(
            "Expected exactly one language function export.",
        ));
    }
    Ok(languages.remove(0))
}
