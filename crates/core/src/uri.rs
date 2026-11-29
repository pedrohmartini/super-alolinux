//! Interpreta links de telefone (`tel:`, `sip:`, `sips:`, `callto:`) recebidos do desktop.
//!
//! Função pura: devolve o destino pronto para [`Config::dial_uri`](crate::config::Config::dial_uri)
//! (número/ramal ou URI SIP completa), ou `None` se o link não for um destino de chamada válido.

/// Extrai o destino de discagem de um link `tel:`/`callto:`/`sip:`/`sips:`.
///
/// - `tel:+55 (11) 99999-0000` → `+5511999990000` (separadores visuais saem).
/// - `sip:2001@pbx.exemplo.com;transport=tls?subject=x` → `sip:2001@pbx.exemplo.com`.
/// - `sip:2001` (sem servidor) → `2001` (usa o servidor da conta).
pub fn parse_dial_target(link: &str) -> Option<String> {
    let link = link.trim();
    let (scheme, rest) = link.split_once(':')?;
    let rest = rest.trim_start_matches('/');
    match scheme.to_ascii_lowercase().as_str() {
        "tel" | "callto" => {
            // `;phone-context=...` e outros parâmetros não fazem parte do número.
            let number = rest.split([';', '?']).next()?;
            let decoded = percent_decode(number)?;
            let clean: String = decoded
                .chars()
                .filter(|c| !matches!(c, ' ' | '-' | '.' | '(' | ')'))
                .collect();
            valid_number(&clean).then_some(clean)
        }
        s @ ("sip" | "sips") => {
            let addr = rest.split([';', '?']).next()?;
            if addr.contains('@') {
                // `#` etc. seguem escapados (%23), como o `dial_uri` espera numa URI SIP.
                let ok = addr
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "@+*.-_:%[]".contains(c));
                ok.then(|| format!("{s}:{addr}"))
            } else {
                let decoded = percent_decode(addr)?;
                valid_number(&decoded).then_some(decoded)
            }
        }
        _ => None,
    }
}

fn valid_number(n: &str) -> bool {
    !n.is_empty()
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '*' | '#' | '_'))
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::parse_dial_target as p;

    #[test]
    fn tel() {
        assert_eq!(p("tel:2001").as_deref(), Some("2001"));
        assert_eq!(
            p("TEL:+55 (11) 99999-0000").as_deref(),
            Some("+5511999990000")
        );
        assert_eq!(
            p("tel:+55%2011%2099999-0000").as_deref(),
            Some("+5511999990000")
        );
        assert_eq!(p("tel:123;phone-context=x").as_deref(), Some("123"));
        assert_eq!(p("tel:*97").as_deref(), Some("*97"));
        assert_eq!(p("tel:*97%23").as_deref(), Some("*97#"));
        assert_eq!(p("callto:2001").as_deref(), Some("2001"));
        // O GIO reescreve `tel:2001` como `tel:///2001` ao montar o GFile.
        assert_eq!(
            p("tel:///+55%2011%2099999-0000").as_deref(),
            Some("+5511999990000")
        );
    }

    #[test]
    fn sip() {
        assert_eq!(
            p("sip:2001@pbx.exemplo.com").as_deref(),
            Some("sip:2001@pbx.exemplo.com")
        );
        assert_eq!(
            p("sips:2001@pbx.exemplo.com;transport=tls?subject=x").as_deref(),
            Some("sips:2001@pbx.exemplo.com")
        );
        assert_eq!(p("sip:2001").as_deref(), Some("2001"));
        assert_eq!(p("sip://2001@h").as_deref(), Some("sip:2001@h"));
    }

    #[test]
    fn invalid() {
        assert_eq!(p(""), None);
        assert_eq!(p("tel:"), None);
        assert_eq!(p("http://exemplo.com"), None);
        assert_eq!(p("tel:12$ab"), None);
        assert_eq!(p("sip:a b@h"), None);
        assert_eq!(p("tel:%zz"), None);
        assert_eq!(p("2001"), None);
    }
}
