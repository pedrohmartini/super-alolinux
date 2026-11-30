//! Cadastro de contatos (`contacts.toml`, ao lado do `config.toml`). Cada contato tem um ou
//! mais números e pode ser favorito. Um número pertence a um só contato.

use crate::store;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};

/// Até este tamanho, um número só de dígitos é tratado como ramal.
const MAX_EXTENSION_DIGITS: usize = 6;
/// Telefones longos casam por este tanto de dígitos finais (ignora DDI, DDD e tronco).
const SUFFIX_DIGITS: usize = 8;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NumberKind {
    #[default]
    Extension,
    Mobile,
    Landline,
    Other,
}

impl NumberKind {
    pub const ALL: [NumberKind; 4] = [
        NumberKind::Extension,
        NumberKind::Mobile,
        NumberKind::Landline,
        NumberKind::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            NumberKind::Extension => "Ramal",
            NumberKind::Mobile => "Celular",
            NumberKind::Landline => "Fixo",
            NumberKind::Other => "Outro",
        }
    }

    /// Palpite para um número vindo de uma chamada ou dos favoritos antigos.
    pub fn guess(number: &str) -> NumberKind {
        let n = normalize(number);
        if !n.is_empty() && n.len() <= MAX_EXTENSION_DIGITS && n.bytes().all(|b| b.is_ascii_digit())
        {
            NumberKind::Extension
        } else {
            NumberKind::Other
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneNumber {
    #[serde(default)]
    pub kind: NumberKind,
    /// Como o usuário digitou; para ligar e comparar, use [`normalize`].
    pub number: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contact {
    /// 0 = ainda não gravado.
    #[serde(default)]
    pub id: u64,
    pub name: String,
    /// Empresa ou setor (opcional).
    #[serde(default)]
    pub company: String,
    #[serde(default)]
    pub favorite: bool,
    /// O primeiro é o número principal.
    #[serde(default)]
    pub numbers: Vec<PhoneNumber>,
}

impl Contact {
    pub fn primary(&self) -> Option<&PhoneNumber> {
        self.numbers.first()
    }

    /// O primeiro ramal: é dele o estado "Livre/Em chamada".
    pub fn extension(&self) -> Option<&PhoneNumber> {
        self.numbers
            .iter()
            .find(|n| n.kind == NumberKind::Extension)
    }

    fn matches(&self, text: &str, digits: &str) -> bool {
        fold(&self.name).contains(text)
            || fold(&self.company).contains(text)
            || (!digits.is_empty()
                && self
                    .numbers
                    .iter()
                    .any(|n| normalize(&n.number).contains(digits)))
    }
}

/// Formato antigo (`favorites.toml`), lido só na migração.
#[derive(Deserialize)]
struct LegacyFavorites {
    #[serde(default)]
    entries: Vec<LegacyFavorite>,
}

#[derive(Deserialize)]
struct LegacyFavorite {
    name: String,
    number: String,
}

/// Por que um contato não pode ser gravado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContactError {
    NoName,
    NoNumber,
    RepeatedNumber(String),
    /// O número já é de outro contato (nome dele).
    NumberTaken {
        number: String,
        owner: String,
    },
}

impl fmt::Display for ContactError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ContactError::NoName => write!(f, "Informe o nome"),
            ContactError::NoNumber => write!(f, "Informe pelo menos um número"),
            ContactError::RepeatedNumber(n) => write!(f, "O número {n} está repetido"),
            ContactError::NumberTaken { number, owner } => {
                write!(f, "O número {number} já é de {owner}")
            }
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contacts {
    #[serde(default)]
    pub entries: Vec<Contact>,
}

impl Contacts {
    pub fn get(&self, id: u64) -> Option<&Contact> {
        self.entries.iter().find(|c| c.id == id)
    }

    /// Grava um contato novo (`id` 0) ou substitui o de mesmo `id`; devolve o `id`.
    /// Linhas de número em branco são descartadas.
    pub fn upsert(&mut self, mut contact: Contact) -> Result<u64, ContactError> {
        contact.name = contact.name.trim().to_string();
        contact.company = contact.company.trim().to_string();
        for n in &mut contact.numbers {
            n.number = n.number.trim().to_string();
        }
        contact.numbers.retain(|n| !n.number.is_empty());
        if contact.name.is_empty() {
            return Err(ContactError::NoName);
        }
        if contact.numbers.is_empty() {
            return Err(ContactError::NoNumber);
        }
        for (i, n) in contact.numbers.iter().enumerate() {
            let key = normalize(&n.number);
            if contact.numbers[..i]
                .iter()
                .any(|o| normalize(&o.number) == key)
            {
                return Err(ContactError::RepeatedNumber(n.number.clone()));
            }
            if let Some(owner) = self.exact_owner(&key).filter(|o| o.id != contact.id) {
                return Err(ContactError::NumberTaken {
                    number: n.number.clone(),
                    owner: owner.name.clone(),
                });
            }
        }
        if contact.id == 0 {
            contact.id = self.entries.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        }
        let id = contact.id;
        match self.entries.iter_mut().find(|c| c.id == id) {
            Some(old) => *old = contact,
            None => self.entries.push(contact),
        }
        Ok(id)
    }

    pub fn remove(&mut self, id: u64) {
        self.entries.retain(|c| c.id != id);
    }

    pub fn set_favorite(&mut self, id: u64, favorite: bool) {
        if let Some(c) = self.entries.iter_mut().find(|c| c.id == id) {
            c.favorite = favorite;
        }
    }

    fn exact_owner(&self, key: &str) -> Option<&Contact> {
        self.entries
            .iter()
            .find(|c| c.numbers.iter().any(|n| normalize(&n.number) == key))
    }

    /// Dono de um número. O número exato tem prioridade; telefones longos também casam pelos
    /// dígitos finais, desde que um único contato sirva.
    pub fn find_by_number(&self, number: &str) -> Option<&Contact> {
        let key = normalize(number);
        if key.is_empty() {
            return None;
        }
        if let Some(c) = self.exact_owner(&key) {
            return Some(c);
        }
        let tail = suffix(&key)?;
        let mut found = self.entries.iter().filter(|c| {
            c.numbers
                .iter()
                .any(|n| suffix(&normalize(&n.number)).as_deref() == Some(&tail))
        });
        let first = found.next()?;
        found.next().is_none().then_some(first)
    }

    /// Nome a exibir para um número: o do contato, senão `fallback` (o que o PBX enviou).
    pub fn display_name(&self, number: &str, fallback: &str) -> String {
        self.find_by_number(number)
            .map_or(fallback, |c| c.name.as_str())
            .to_string()
    }

    /// Sugestões para o que está sendo digitado na tela de discagem, com o número a ligar.
    /// Por número: o que casa (começo antes do meio). Por nome ou empresa: o principal
    /// (começo de palavra antes do meio). Favoritos vêm primeiro entre iguais.
    pub fn suggest(&self, query: &str, limit: usize) -> Vec<(&Contact, &PhoneNumber)> {
        let query = query.trim();
        if query.is_empty() {
            return Vec::new();
        }
        let (text, digits) = (fold(query), normalize(query));
        let by_number = is_phone_like(query);
        let mut found: Vec<_> = self
            .search("")
            .into_iter()
            .filter_map(|c| {
                if by_number {
                    let starts = |n: &&PhoneNumber| normalize(&n.number).starts_with(&digits);
                    let contains = |n: &&PhoneNumber| normalize(&n.number).contains(&digits);
                    match c.numbers.iter().find(starts) {
                        Some(n) => Some((0, c, n)),
                        None => c.numbers.iter().find(contains).map(|n| (1, c, n)),
                    }
                } else {
                    if !c.matches(&text, "") {
                        return None;
                    }
                    let word = |s: &str| {
                        let s = fold(s);
                        s.starts_with(&text) || s.contains(&format!(" {text}"))
                    };
                    let rank = u8::from(!(word(&c.name) || word(&c.company)));
                    c.primary().map(|n| (rank, c, n))
                }
            })
            .collect();
        // Ordenação estável: preserva a ordem alfabética.
        found.sort_by_key(|(rank, c, _)| (*rank, !c.favorite));
        found
            .into_iter()
            .take(limit)
            .map(|(_, c, n)| (c, n))
            .collect()
    }

    /// Quando se digita um nome e manda ligar: o número da primeira sugestão, para preencher
    /// o campo. `None` se o texto já é um número, um endereço SIP ou um número cadastrado.
    pub fn completion(&self, typed: &str) -> Option<String> {
        let typed = typed.trim();
        if is_phone_like(typed)
            || typed.contains(['@', ':'])
            || self.find_by_number(typed).is_some()
        {
            return None;
        }
        self.suggest(typed, 1)
            .first()
            .map(|(_, n)| normalize(&n.number))
    }

    /// Em ordem alfabética (sem diferenciar maiúsculas e acentos), filtrados por nome, empresa
    /// ou parte do número. Consulta vazia devolve todos.
    pub fn search(&self, query: &str) -> Vec<&Contact> {
        let query = query.trim();
        let text = fold(query);
        let digits = if is_phone_like(query) {
            normalize(query)
        } else {
            String::new()
        };
        let mut out: Vec<&Contact> = self
            .entries
            .iter()
            .filter(|c| c.matches(&text, &digits))
            .collect();
        out.sort_by_cached_key(|c| (fold(&c.name), c.id));
        out
    }

    pub fn favorites(&self) -> Vec<&Contact> {
        let mut out = self.search("");
        out.retain(|c| c.favorite);
        out
    }

    /// Ramais a monitorar (BLF): os dos favoritos.
    pub fn watched_numbers(&self) -> Vec<String> {
        self.favorites()
            .iter()
            .flat_map(|c| &c.numbers)
            .filter(|n| n.kind == NumberKind::Extension)
            .map(|n| normalize(&n.number))
            .collect()
    }

    /// Converte os favoritos do formato antigo (`favorites.toml`).
    fn from_favorites(old: LegacyFavorites) -> Contacts {
        let mut contacts = Contacts::default();
        for f in old.entries {
            // Repetidos depois de normalizar ficam só uma vez.
            let _ = contacts.upsert(Contact {
                name: if f.name.trim().is_empty() {
                    f.number.clone()
                } else {
                    f.name
                },
                favorite: true,
                numbers: vec![PhoneNumber {
                    kind: NumberKind::guess(&f.number),
                    number: f.number,
                }],
                ..Contact::default()
            });
        }
        contacts
    }
}

fn is_phone_like(s: &str) -> bool {
    s.chars().any(|c| c.is_ascii_digit())
        && s.chars()
            .all(|c| c.is_ascii_digit() || " -.()+*#".contains(c))
}

/// Forma de ligar e comparar: tira espaços, traços, pontos e parênteses de telefones.
/// Usuários SIP com letras (ex.: `maria.silva`) ficam como estão.
pub fn normalize(number: &str) -> String {
    let number = number.trim();
    if is_phone_like(number) {
        number
            .chars()
            .filter(|c| !matches!(c, ' ' | '-' | '.' | '(' | ')'))
            .collect()
    } else {
        number.to_string()
    }
}

/// Dígitos finais de um telefone longo (`None` para ramais, códigos e usuários).
fn suffix(normalized: &str) -> Option<String> {
    let digits = normalized.strip_prefix('+').unwrap_or(normalized);
    (digits.len() >= SUFFIX_DIGITS && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| digits[digits.len() - SUFFIX_DIGITS..].to_string())
}

/// Minúsculas sem os acentos do português, para ordenar e buscar.
fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            other => other,
        })
        .collect()
}

/// Os contatos ficam ao lado do `config.toml`.
pub fn contacts_path(config_path: &Path) -> Option<PathBuf> {
    config_path.parent().map(|d| d.join("contacts.toml"))
}

/// Lê um TOML sem esconder erros: `Ok(None)` se o arquivo não existe.
fn read<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    toml::from_str(&text)
        .map(Some)
        .map_err(|e| format!("{}: {}", path.display(), e.message()))
}

/// Abre o cadastro. Na primeira vez converte o `favorites.toml` ao lado, que vira
/// `favorites.toml.bak`. Com erro, quem chama **não deve gravar**: apagaria o arquivo.
pub fn open(path: &Path) -> Result<Contacts, String> {
    if let Some(contacts) = read(path)? {
        return Ok(contacts);
    }
    let old_path = path.with_file_name("favorites.toml");
    let Some(old) = read::<LegacyFavorites>(&old_path)? else {
        return Ok(Contacts::default());
    };
    let contacts = Contacts::from_favorites(old);
    store::save(path, &contacts)?;
    std::fs::rename(&old_path, old_path.with_extension("toml.bak"))
        .map_err(|e| format!("{}: {e}", old_path.display()))?;
    Ok(contacts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contact(name: &str, numbers: &[&str]) -> Contact {
        Contact {
            name: name.into(),
            numbers: numbers
                .iter()
                .map(|n| PhoneNumber {
                    kind: NumberKind::guess(n),
                    number: n.to_string(),
                })
                .collect(),
            ..Contact::default()
        }
    }

    fn tmp(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("alolinux-contacts-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn upsert_creates_edits_and_trims() {
        let mut c = Contacts::default();
        let ana = c
            .upsert(contact("  Ana ", &[" 1002 ", "", "(11) 90000-0000"]))
            .unwrap();
        let bia = c.upsert(contact("Bia", &["1003"])).unwrap();
        assert_ne!(ana, bia);
        let saved = c.get(ana).unwrap();
        assert_eq!(saved.name, "Ana");
        assert_eq!(saved.numbers.len(), 2);
        // Editar mantendo o próprio número não conflita.
        let mut edit = saved.clone();
        edit.name = "Ana Souza".into();
        assert_eq!(c.upsert(edit), Ok(ana));
        assert_eq!(c.entries.len(), 2);
        c.remove(ana);
        assert!(c.get(ana).is_none());
    }

    #[test]
    fn upsert_rejects_invalid() {
        let mut c = Contacts::default();
        c.upsert(contact("Ana", &["1002"])).unwrap();
        assert_eq!(c.upsert(contact(" ", &["1"])), Err(ContactError::NoName));
        assert_eq!(c.upsert(contact("X", &[" "])), Err(ContactError::NoNumber));
        assert_eq!(
            c.upsert(contact("X", &["90000-0000", "900000000"])),
            Err(ContactError::RepeatedNumber("900000000".into()))
        );
        assert_eq!(
            c.upsert(contact("X", &["10 02"])),
            Err(ContactError::NumberTaken {
                number: "10 02".into(),
                owner: "Ana".into()
            })
        );
        assert_eq!(c.entries.len(), 1);
    }

    #[test]
    fn find_by_number_matches_exact_then_suffix() {
        let mut c = Contacts::default();
        c.upsert(contact("Ramal", &["1002"])).unwrap();
        c.upsert(contact("Cel", &["(11) 90000-0001"])).unwrap();
        let name = |c: &Contacts, n: &str| c.find_by_number(n).map(|x| x.name.clone());
        assert_eq!(name(&c, "1002").as_deref(), Some("Ramal"));
        assert_eq!(name(&c, "11002"), None);
        assert_eq!(name(&c, "+5511900000001").as_deref(), Some("Cel"));
        assert_eq!(name(&c, "011900000001").as_deref(), Some("Cel"));
        assert_eq!(name(&c, ""), None);
        // Mesmo final em outro DDD: o exato vence; sem exato, não adivinha.
        c.upsert(contact("Outro", &["21900000001"])).unwrap();
        assert_eq!(name(&c, "21900000001").as_deref(), Some("Outro"));
        assert_eq!(name(&c, "11900000001").as_deref(), Some("Cel"));
        assert_eq!(name(&c, "+5511900000001"), None);
    }

    #[test]
    fn display_name_prefers_the_contact() {
        let mut c = Contacts::default();
        c.upsert(contact("Ana", &["1002"])).unwrap();
        assert_eq!(c.display_name("1002", "Ramal 1002"), "Ana");
        assert_eq!(c.display_name("1003", "Bia PBX"), "Bia PBX");
        assert_eq!(c.display_name("", ""), "");
    }

    #[test]
    fn suggestions_rank_prefix_then_favorites() {
        let mut c = Contacts::default();
        c.upsert(contact("Ana", &["2100"])).unwrap();
        c.upsert(contact("Bia Santana", &["1002", "11900000000"]))
            .unwrap();
        let mut caio = contact("Caio", &["1003"]);
        caio.favorite = true;
        c.upsert(caio).unwrap();
        let got = |q: &str, limit| -> Vec<String> {
            c.suggest(q, limit)
                .iter()
                .map(|(x, n)| format!("{} {}", x.name, n.number))
                .collect()
        };
        assert!(got("", 4).is_empty());
        assert!(got("  ", 4).is_empty());
        assert_eq!(got("100", 4), ["Caio 1003", "Bia Santana 1002", "Ana 2100"]);
        assert_eq!(got("100", 1), ["Caio 1003"]);
        assert_eq!(got("(11) 9", 4), ["Bia Santana 11900000000"]);
        assert_eq!(got("ana", 4), ["Ana 2100", "Bia Santana 1002"]);
        assert_eq!(got("sant", 4), ["Bia Santana 1002"]);
        assert!(got("zzz", 4).is_empty());
    }

    #[test]
    fn completion_only_for_names() {
        let mut c = Contacts::default();
        c.upsert(contact("Ana", &["10-02"])).unwrap();
        c.upsert(contact("Suporte", &["ana.ti"])).unwrap();
        assert_eq!(c.completion(" an ").as_deref(), Some("1002"));
        assert_eq!(c.completion("10"), None);
        assert_eq!(c.completion("ana.ti"), None);
        assert_eq!(c.completion("sip:ana@pbx"), None);
        assert_eq!(c.completion("zzz"), None);
        assert_eq!(c.completion(""), None);
    }

    #[test]
    fn search_sorts_and_filters_ignoring_accents() {
        let mut c = Contacts::default();
        c.upsert(contact("bruno", &["1003"])).unwrap();
        c.upsert(contact("Álvaro", &["(11) 3000-0000"])).unwrap();
        let mut carla = contact("Carla", &["maria.silva"]);
        carla.company = "Suporte".into();
        c.upsert(carla).unwrap();
        let names =
            |q: &str| -> Vec<String> { c.search(q).iter().map(|x| x.name.clone()).collect() };
        assert_eq!(names(""), ["Álvaro", "bruno", "Carla"]);
        assert_eq!(names("alva"), ["Álvaro"]);
        assert_eq!(names("supor"), ["Carla"]);
        assert_eq!(names("3000-00"), ["Álvaro"]);
        assert_eq!(names("100"), ["bruno"]);
        assert!(names("zzz").is_empty());
    }

    #[test]
    fn watches_only_extensions_of_favorites() {
        let mut c = Contacts::default();
        let ana = c.upsert(contact("Ana", &["11900000000", "1002"])).unwrap();
        c.upsert(contact("Bia", &["1003"])).unwrap();
        assert!(c.watched_numbers().is_empty());
        c.set_favorite(ana, true);
        assert_eq!(c.watched_numbers(), ["1002"]);
        assert_eq!(c.favorites().len(), 1);
        assert_eq!(c.get(ana).unwrap().extension().unwrap().number, "1002");
    }

    #[test]
    fn open_migrates_favorites_once_and_keeps_a_backup() {
        let dir = tmp("migrate");
        let path = dir.join("contacts.toml");
        let old = ["Maria:1002", "Fornecedor:1130000000"].map(|f| {
            let (name, number) = f.split_once(':').unwrap();
            format!("[[entries]]\nname = \"{name}\"\nnumber = \"{number}\"\n")
        });
        std::fs::write(dir.join("favorites.toml"), old.concat()).unwrap();
        let c = open(&path).unwrap();
        assert_eq!(c.entries.len(), 2);
        assert!(c.entries.iter().all(|x| x.favorite));
        assert_eq!(c.entries[0].numbers[0].kind, NumberKind::Extension);
        assert_eq!(c.entries[1].numbers[0].kind, NumberKind::Other);
        assert!(!dir.join("favorites.toml").exists());
        assert!(dir.join("favorites.toml.bak").exists());
        assert_eq!(open(&path).unwrap(), c);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_reports_corrupt_files_and_leaves_them() {
        let dir = tmp("corrupt");
        let path = dir.join("contacts.toml");
        assert_eq!(open(&path).unwrap(), Contacts::default());
        assert!(!path.exists());
        std::fs::write(&path, "isto não é [toml").unwrap();
        assert!(open(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "isto não é [toml");
        std::fs::remove_file(&path).unwrap();
        std::fs::write(dir.join("favorites.toml"), "[[").unwrap();
        assert!(open(&path).is_err());
        assert!(dir.join("favorites.toml").exists() && !path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
