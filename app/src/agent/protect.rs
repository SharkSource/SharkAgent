//! As chaves do `providers.json` ficam cifradas pelo Windows (DPAPI): só esta conta, neste
//! computador, consegue abri-las. Quem editar o arquivo à mão pode colar a chave como ela é.

/// Vem antes do que foi cifrado, em hexadecimal.
const MARK: &str = "dpapi:";

pub fn is_protected(value: &str) -> bool {
    value.starts_with(MARK)
}

/// `None` se o Windows recusar.
pub fn protect(value: &str) -> Option<String> {
    let bytes = crypt(value.as_bytes(), true)?;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Some(format!("{MARK}{hex}"))
}

/// O valor como o usuário o digitou. `None` se foi cifrado em outra conta ou outro computador.
pub fn reveal(value: &str) -> Option<String> {
    let Some(hex) = value.strip_prefix(MARK) else {
        return Some(value.to_owned());
    };
    let bytes: Option<Vec<u8>> = hex
        .as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect();
    String::from_utf8(crypt(&bytes?, false)?).ok()
}

#[cfg(windows)]
fn crypt(data: &[u8], close: bool) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    use windows::core::PCWSTR;

    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(data.len()).ok()?,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: a entrada vive até o fim da chamada, que só a lê; a saída é alocada pelo Windows
    // e liberada aqui, depois de copiada.
    unsafe {
        if close {
            CryptProtectData(
                &input,
                PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
        .ok()?;
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(output.pbData.cast())));
        Some(bytes)
    }
}

/// Fora do Windows só roda o modo de console, usado para desenvolver.
#[cfg(not(windows))]
fn crypt(_: &[u8], _: bool) -> Option<Vec<u8>> {
    None
}
