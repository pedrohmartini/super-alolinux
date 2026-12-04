//! Preparação do número a discar: limpeza de formatação e prefixo de linha externa.
//!
//! Funções puras. O histórico, os contatos e a tela guardam o número **sem** o prefixo
//! ([`clean_target`]); o prefixo só entra na hora de montar a URI ([`outgoing_target`]).

/// Separadores visuais de telefone que somem na limpeza (o espaço "não separável" vem de sites).
fn is_separator(c: char) -> bool {
    matches!(c, ' ' | '-' | '.' | '(' | ')' | '/' | '\u{a0}' | '\t')
}

/// Parece telefone digitado/colado: tem dígito e só dígitos, `+ * #` e separadores.
fn is_phone_like(s: &str) -> bool {
    s.chars().any(|c| c.is_ascii_digit())
        && s.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '+' | '*' | '#') || is_separator(c))
}

/// Destino digitado → destino discável, **sem** prefixo: `(11) 3000-0000` → `1130000000`.
///
/// Só mexe no que parece telefone; usuários SIP (`maria.silva`), URIs e códigos ficam como estão.
pub fn clean_target(target: &str) -> String {
    let t = target.trim();
    if is_phone_like(t) {
        t.chars().filter(|c| !is_separator(*c)).collect()
    } else {
        t.to_string()
    }
}

/// Texto colado no campo de discagem → número limpo, ou `None` para deixar como veio.
///
/// - `(11) 3000-0000` → `1130000000`; `+55 11 3000-0000` → `+551130000000`.
/// - `Tel: (11) 3000-0000` → `1130000000`: com letras, só se houver **um** trecho com cara de
///   telefone (8 dígitos ou mais). Na dúvida (dois números, nome com número curto) não mexe.
/// - URIs SIP (`sip:`, `@`) e códigos com `*`/`#` não mudam.
pub fn clean_pasted(text: &str) -> Option<String> {
    let t = text.trim();
    let lower = t.to_ascii_lowercase();
    if t.contains(['@', '*', '#']) || lower.starts_with("sip:") || lower.starts_with("sips:") {
        return None;
    }
    let candidate = if t.chars().any(|c| c.is_alphabetic()) {
        let runs: Vec<&str> = t
            .split(|c: char| !(c.is_ascii_digit() || c == '+' || is_separator(c)))
            .filter(|r| r.chars().filter(char::is_ascii_digit).count() >= 8)
            .collect();
        match runs.as_slice() {
            [one] => *one,
            _ => return None,
        }
    } else {
        t
    };
    let candidate = candidate.trim_matches(is_separator);
    // `+` só vale no começo.
    let plus = candidate.starts_with('+');
    let digits: String = candidate.chars().filter(char::is_ascii_digit).collect();
    if digits.is_empty() || !is_phone_like(candidate) || candidate.chars().skip(1).any(|c| c == '+')
    {
        return None;
    }
    Some(if plus { format!("+{digits}") } else { digits })
}

/// Regras do prefixo de linha externa (seção `[dial]` da configuração).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DialPlan<'a> {
    /// Prefixo para sair do PBX (ex.: `0`). Vazio = desligado.
    pub outside_prefix: &'a str,
    /// Quantidade de dígitos de um ramal: números com exatamente esse tamanho não levam prefixo.
    pub extension_digits: usize,
}

/// Destino que vai para a URI SIP: limpo e, se for número externo, com o prefixo.
///
/// Com o prefixo `0` e ramais de 4 dígitos:
/// - `1153` (ramal) → `1153`; `*97`, `maria.silva`, `sip:…` → sem mudança;
/// - `30000000`, `1130000001`, `21999991111`, `190`, `08001234567` → `0` + número;
/// - `+55 11 3000-0000` → `01130000000` (o `+55` sai);
/// - `011999992222` (o `0` já foi digitado, por costume) → sem mudança.
pub fn outgoing_target(target: &str, plan: DialPlan) -> String {
    let t = clean_target(target);
    let prefix = plan.outside_prefix.trim();
    if prefix.is_empty() {
        return t;
    }
    let national = t.strip_prefix("+55").unwrap_or(&t);
    if !national.bytes().all(|b| b.is_ascii_digit()) || national.is_empty() {
        // URI, usuário com letras, código `*`, internacional (`+1…`): o PBX decide.
        return t;
    }
    if national.len() == plan.extension_digits && !t.starts_with('+') {
        return t;
    }
    if already_prefixed(national, prefix) {
        return national.to_string();
    }
    format!("{prefix}{national}")
}

/// O número já começa com o prefixo seguido de um número brasileiro completo?
///
/// Só se aplica a prefixos começando com `0`: nenhum telefone ou DDD brasileiro começa com `0`,
/// então `0` + DDD (`11`–`99`, sem `0` no segundo dígito) + número, ou `0` + número local, só
/// pode ser o prefixo digitado. `0800`/`0300`/`0500`/`0900` não casam (não existe DDD `80` etc.).
fn already_prefixed(number: &str, prefix: &str) -> bool {
    if !prefix.starts_with('0') {
        return false;
    }
    let Some(rest) = number.strip_prefix(prefix) else {
        return false;
    };
    // Prefixo + `0800 123 4567` (e 0300/0500/0900).
    if is_special_service(rest) {
        return true;
    }
    let b = rest.as_bytes();
    match b.len() {
        8 | 9 => b[0] != b'0',
        10 | 11 => b[0] != b'0' && b[1] != b'0',
        _ => false,
    }
}

/// `0800 123 4567`, `0300…`, `0500…`, `0900…` (11 dígitos).
fn is_special_service(n: &str) -> bool {
    n.len() == 11
        && ["0300", "0500", "0800", "0900"]
            .iter()
            .any(|p| n.starts_with(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAN: DialPlan = DialPlan {
        outside_prefix: "0",
        extension_digits: 4,
    };

    fn out(t: &str) -> String {
        outgoing_target(t, PLAN)
    }

    #[test]
    fn clean_target_strips_phone_formatting_only() {
        assert_eq!(clean_target(" (11) 3000-0000 "), "1130000000");
        assert_eq!(clean_target("11.3000.0000"), "1130000000");
        assert_eq!(clean_target("+55 11 3000\u{a0}0000"), "+551130000000");
        assert_eq!(clean_target("1153"), "1153");
        assert_eq!(clean_target("*97"), "*97");
        assert_eq!(clean_target("maria.silva"), "maria.silva");
        assert_eq!(clean_target("sip:2001@pbx"), "sip:2001@pbx");
    }

    #[test]
    fn clean_pasted_phone() {
        assert_eq!(
            clean_pasted("(11) 3000-0000").as_deref(),
            Some("1130000000")
        );
        assert_eq!(
            clean_pasted(" +55 (11) 3000-0000\n").as_deref(),
            Some("+551130000000")
        );
        assert_eq!(
            clean_pasted("0800 123 4567").as_deref(),
            Some("08001234567")
        );
        assert_eq!(clean_pasted("1153").as_deref(), Some("1153"));
    }

    #[test]
    fn clean_pasted_extracts_single_number_from_text() {
        assert_eq!(
            clean_pasted("Tel: (11) 3000-0000").as_deref(),
            Some("1130000000")
        );
        assert_eq!(
            clean_pasted("WhatsApp +55 16 99999-0000").as_deref(),
            Some("+5516999990000")
        );
        assert_eq!(
            clean_pasted("SuporteNegocio1130000001").as_deref(),
            Some("1130000001")
        );
        assert_eq!(
            clean_pasted("tel:1130000000").as_deref(),
            Some("1130000000")
        );
    }

    #[test]
    fn clean_pasted_leaves_doubtful_text_alone() {
        assert_eq!(clean_pasted("Maria"), None);
        assert_eq!(clean_pasted("Sala 2"), None);
        assert_eq!(clean_pasted("(11) 3000-0000 ou (11) 3000-0002"), None);
        assert_eq!(clean_pasted("sip:2001@pbx"), None);
        assert_eq!(clean_pasted("*97"), None);
        assert_eq!(clean_pasted("16+3331"), None);
        assert_eq!(clean_pasted(""), None);
    }

    #[test]
    fn prefix_off_only_cleans() {
        let plan = DialPlan {
            outside_prefix: "",
            extension_digits: 4,
        };
        assert_eq!(outgoing_target("(11) 3000-0000", plan), "1130000000");
        assert_eq!(outgoing_target("+55 11 3000-0000", plan), "+551130000000");
    }

    #[test]
    fn extensions_and_non_numbers_get_no_prefix() {
        assert_eq!(out("1153"), "1153");
        assert_eq!(out("*97"), "*97");
        assert_eq!(out("1#"), "1#");
        assert_eq!(out("maria.silva"), "maria.silva");
        assert_eq!(out("sip:2001@pbx"), "sip:2001@pbx");
        assert_eq!(out("+1 202 555 0100"), "+12025550100");
    }

    #[test]
    fn external_numbers_get_prefix() {
        assert_eq!(out("30000000"), "030000000");
        assert_eq!(out("999990000"), "0999990000");
        assert_eq!(out("(11) 3000-0001"), "01130000001");
        assert_eq!(out("21999991111"), "021999991111");
        assert_eq!(out("190"), "0190");
        assert_eq!(out("40041234"), "040041234");
        assert_eq!(out("12345"), "012345");
        assert_eq!(out("+55 11 3000-0000"), "01130000000");
    }

    #[test]
    fn special_services_get_prefix_even_starting_with_zero() {
        assert_eq!(out("0800 123 4567"), "008001234567");
        assert_eq!(out("03001234567"), "003001234567");
        assert_eq!(out("0500 123 4567"), "005001234567");
        assert_eq!(out("09001234567"), "009001234567");
    }

    #[test]
    fn prefix_typed_by_habit_is_not_doubled() {
        assert_eq!(out("011999992222"), "011999992222");
        assert_eq!(out("0 11 3000-0000"), "01130000000");
        assert_eq!(out("030000000"), "030000000");
        assert_eq!(out("0999990000"), "0999990000");
        assert_eq!(out("008001234567"), "008001234567");
    }

    #[test]
    fn other_prefixes_and_extension_sizes() {
        let plan = DialPlan {
            outside_prefix: "9",
            extension_digits: 3,
        };
        assert_eq!(outgoing_target("201", plan), "201");
        assert_eq!(outgoing_target("1153", plan), "91153");
        // Com prefixo que não começa com 0 não dá para saber se já foi digitado: sempre põe.
        assert_eq!(outgoing_target("999990000", plan), "9999990000");
    }
}
