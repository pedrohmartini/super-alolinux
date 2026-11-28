//! Ida e volta no chaveiro REAL do sistema (Secret Service), com um serviço de teste.
//! Pode pedir para destravar o chaveiro na tela.
//!   cargo test -p alolinux-core --test keyring_system -- --ignored --nocapture

use alolinux_core::secrets::{SecretStore, SystemKeyring};

#[test]
#[ignore = "usa o chaveiro real do sistema (pode abrir um pedido de senha)"]
fn system_keyring_round_trip() {
    let store = SystemKeyring::with_service("super-alolinux-test");
    let key = format!("teste-{}@exemplo", std::process::id());

    assert_eq!(store.get(&key).expect("ler (chaveiro indisponível?)"), None);
    store.set(&key, "segredo de teste").expect("gravar");
    assert_eq!(
        store.get(&key).unwrap().as_deref(),
        Some("segredo de teste")
    );
    store.set(&key, "outro").expect("sobrescrever");
    assert_eq!(store.get(&key).unwrap().as_deref(), Some("outro"));
    store.delete(&key).expect("apagar");
    assert_eq!(store.get(&key).unwrap(), None);
    // apagar o que não existe não é erro
    store.delete(&key).unwrap();
}
