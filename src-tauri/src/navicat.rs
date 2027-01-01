use std::fs;
use std::path::Path;

use aes::Aes128;
use blowfish::Blowfish;
use cipher::block_padding::Pkcs7;
use cipher::{BlockCipherDecrypt, BlockCipherEncrypt, BlockModeDecrypt, KeyInit, KeyIvInit};
use quick_xml::events::Event;
use quick_xml::{Reader, XmlVersion};
use serde::Serialize;
use sha1::{Digest, Sha1};
use zeroize::Zeroize;

use crate::driver::SshAuthType;
use crate::error::AppError;

type Aes128CbcDec = cbc::Decryptor<Aes128>;

const NAVICAT_12_KEY: &[u8; 16] = b"libcckeylibcckey";
const NAVICAT_12_IV: &[u8; 16] = b"libcciv libcciv ";
const NAVICAT_11_KEY_SEED: &[u8] = b"3DC5CA39";

#[derive(Debug, Clone, Serialize)]
pub struct NcxConnectionPreview {
    pub index: usize,
    pub name: String,
    pub group_name: Option<String>,
    pub db_type: Option<String>,
    pub original_type: String,
    pub supported: bool,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub has_password: bool,
    pub password_decrypted: bool,
    pub tls_enabled: bool,
    pub ssh_enabled: bool,
    pub ssh_host: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ParsedNcxConnection {
    pub preview: NcxConnectionPreview,
    pub password: Option<String>,
    pub ca_cert_path: Option<String>,
    pub ssh_port: u16,
    pub ssh_username: String,
    pub ssh_auth_type: SshAuthType,
    pub ssh_key_path: Option<String>,
    pub ssh_secret: Option<String>,
}

impl Drop for ParsedNcxConnection {
    fn drop(&mut self) {
        if let Some(ref mut p) = self.password {
            p.zeroize();
        }
        if let Some(ref mut s) = self.ssh_secret {
            s.zeroize();
        }
    }
}

/// Decrypts a Navicat 12+ hex-encoded password using AES-128-CBC (PKCS#7 padding).
pub fn decrypt_navicat_12(hex_str: &str) -> Result<String, AppError> {
    let mut data = hex::decode(hex_str.trim())
        .map_err(|e| AppError::Crypto(format!("Invalid Navicat 12+ hex: {e}")))?;
    if data.is_empty() || data.len() % 16 != 0 {
        data.zeroize();
        return Err(AppError::Crypto(
            "Invalid Navicat 12+ ciphertext length".into(),
        ));
    }

    let decryptor = Aes128CbcDec::new(NAVICAT_12_KEY.into(), NAVICAT_12_IV.into());
    let plain = decryptor
        .decrypt_padded::<Pkcs7>(&mut data)
        .map_err(|_| AppError::Crypto("Navicat 12+ AES padding verification failed".into()))?;
    let res = String::from_utf8(plain.to_vec())
        .map_err(|e| AppError::Crypto(format!("Decrypted Navicat password is not UTF-8: {e}")));
    data.zeroize();
    res
}

/// Decrypts a Navicat 11 hex-encoded password using Blowfish-CBC-like chaining.
pub fn decrypt_navicat_11(hex_str: &str) -> Result<String, AppError> {
    let ciphertext = hex::decode(hex_str.trim())
        .map_err(|e| AppError::Crypto(format!("Invalid Navicat 11 hex: {e}")))?;
    if ciphertext.is_empty() {
        return Ok(String::new());
    }

    let digest = Sha1::digest(NAVICAT_11_KEY_SEED);
    let cipher: Blowfish = Blowfish::new_from_slice(&digest[..20])
        .map_err(|e| AppError::Crypto(format!("Blowfish init failed: {e}")))?;

    let mut cur_iv = [0xffu8; 8];
    cipher.encrypt_block((&mut cur_iv).into());

    let mut out = Vec::with_capacity(ciphertext.len());
    let full_blocks = ciphertext.len() / 8;
    for i in 0..full_blocks {
        let chunk = &ciphertext[i * 8..(i + 1) * 8];
        let mut block = [0u8; 8];
        block.copy_from_slice(chunk);
        cipher.decrypt_block((&mut block).into());
        for j in 0..8 {
            out.push(block[j] ^ cur_iv[j]);
            cur_iv[j] ^= chunk[j];
        }
        block.zeroize();
    }

    let rem = ciphertext.len() % 8;
    if rem > 0 {
        cipher.encrypt_block((&mut cur_iv).into());
        let tail = &ciphertext[full_blocks * 8..];
        for j in 0..rem {
            out.push(tail[j] ^ cur_iv[j]);
        }
    }
    cur_iv.zeroize();

    let res = String::from_utf8(out.clone())
        .map_err(|e| AppError::Crypto(format!("Decrypted Navicat 11 password is not UTF-8: {e}")));
    out.zeroize();
    res
}

fn try_decrypt_navicat(hex_str: &str, prefer_v12: bool) -> Result<String, AppError> {
    let trimmed = hex_str.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if prefer_v12 {
        decrypt_navicat_12(trimmed).or_else(|_| decrypt_navicat_11(trimmed))
    } else {
        decrypt_navicat_11(trimmed).or_else(|_| decrypt_navicat_12(trimmed))
    }
}

fn is_truthy_attr(v: &str) -> bool {
    let lower = v.trim().to_ascii_lowercase();
    matches!(lower.as_str(), "true" | "1" | "yes")
}

fn map_conn_type(raw: &str) -> (Option<String>, bool, u16) {
    match raw.trim().to_ascii_uppercase().as_str() {
        "MYSQL" => (Some("mysql".into()), true, 3306),
        "MARIADB" => (Some("mariadb".into()), true, 3306),
        "PGSQL" | "POSTGRESQL" => (Some("postgres".into()), true, 5432),
        "ORA" | "ORACLE" => (None, false, 1521),
        "SQLITE" => (Some("sqlite".into()), true, 0),
        "MSSQL" | "SQLSERVER" => (Some("mssql".into()), true, 1433),
        "MONGODB" | "MONGO" => (Some("mongodb".into()), true, 27017),
        "REDIS" => (Some("redis".into()), true, 6379),
        "CLICKHOUSE" => (Some("clickhouse".into()), true, 8123),
        _ => (None, false, 3306),
    }
}

const MAX_NCX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_GROUP_DEPTH: usize = 32;
const MAX_NCX_CONNECTIONS: usize = 2000;

fn sanitize_imported_path(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !s.contains('\0') && !s.chars().any(|c| c.is_ascii_control()))
}

/// Parses a Navicat `.ncx` XML connection export file strictly inside Rust.
pub fn parse_ncx_file(path: &Path) -> Result<Vec<ParsedNcxConnection>, AppError> {
    let meta = fs::metadata(path)
        .map_err(|e| AppError::InvalidInput(format!("Failed to inspect .ncx file: {e}")))?;
    if !meta.is_file() {
        return Err(AppError::InvalidInput(
            "Navicat .ncx path must be a regular file".into(),
        ));
    }
    if meta.len() > MAX_NCX_FILE_BYTES {
        return Err(AppError::InvalidInput(
            "Navicat .ncx file exceeds maximum allowed size (16 MB)".into(),
        ));
    }
    let mut xml = fs::read_to_string(path)
        .map_err(|e| AppError::InvalidInput(format!("Failed to read .ncx file: {e}")))?;
    let res = parse_ncx_str(&xml);
    xml.zeroize();
    res
}

pub fn parse_ncx_str(xml: &str) -> Result<Vec<ParsedNcxConnection>, AppError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut prefer_v12 = true;
    let mut group_stack: Vec<String> = Vec::new();
    let mut out = Vec::new();

    let parse_elem = |e: &quick_xml::events::BytesStart<'_>,
                      prefer_v12: bool,
                      index: usize,
                      ancestor_group: Option<&str>|
     -> Result<ParsedNcxConnection, AppError> {
        let mut name = String::new();
        let mut attr_group: Option<String> = None;
        let mut orig_type = String::from("MYSQL");
        let mut host = String::new();
        let mut db_file_name = String::new();
        let mut port: Option<u16> = None;
        let mut username = String::new();
        let mut raw_pw = String::new();
        let mut tls_enabled = false;
        let mut ca_cert_path: Option<String> = None;
        let mut ssh_enabled = false;
        let mut ssh_host: Option<String> = None;
        let mut ssh_port: u16 = 22;
        let mut ssh_username = String::new();
        let mut ssh_auth_type = SshAuthType::Password;
        let mut ssh_key_path: Option<String> = None;
        let mut raw_ssh_pw = String::new();
        let mut raw_ssh_passphrase = String::new();

        for attr in e.attributes().flatten() {
            let key = attr.key.as_ref();
            let val = attr
                .normalized_value(XmlVersion::Implicit1_0)
                .map_err(|err| AppError::InvalidInput(format!("Invalid XML attribute: {err}")))?;
            let v = val.trim();
            match key {
                "ConnectionName" | "Name" => name = v.to_string(),
                "GroupName" | "Group" | "FolderName" => {
                    if !v.is_empty() {
                        attr_group = Some(v.to_string());
                    }
                }
                "ConnType" => orig_type = v.to_string(),
                "Host" => host = v.to_string(),
                "DatabaseFileName" => db_file_name = v.to_string(),
                "Port" => port = v.parse::<u16>().ok(),
                "UserName" | "Username" => username = v.to_string(),
                "Password" => raw_pw = v.to_string(),
                "SSL" => tls_enabled = is_truthy_attr(v),
                "SSL_CA" => {
                    if !v.is_empty() {
                        ca_cert_path = Some(v.to_string());
                    }
                }
                "SSH" => ssh_enabled = is_truthy_attr(v),
                "SSH_Host" => {
                    if !v.is_empty() {
                        ssh_host = Some(v.to_string());
                    }
                }
                "SSH_Port" => {
                    if let Ok(p) = v.parse::<u16>() {
                        ssh_port = p;
                    }
                }
                "SSH_UserName" => ssh_username = v.to_string(),
                "SSH_Authtype" => {
                    let lower = v.to_ascii_lowercase();
                    if lower.contains("key") || lower.contains("public") {
                        ssh_auth_type = SshAuthType::PrivateKey;
                    } else {
                        ssh_auth_type = SshAuthType::Password;
                    }
                }
                "SSH_PrivateKey" => {
                    if !v.is_empty() {
                        ssh_key_path = Some(v.to_string());
                    }
                }
                "SSH_Password" => raw_ssh_pw = v.to_string(),
                "SSH_Passphrase" => raw_ssh_passphrase = v.to_string(),
                _ => {}
            }
        }

        let (db_type, supported, default_port) = map_conn_type(&orig_type);
        let is_sqlite = db_type.as_deref() == Some("sqlite");
        if is_sqlite {
            if !db_file_name.is_empty() {
                host = db_file_name;
            }
            host = sanitize_imported_path(Some(host)).unwrap_or_default();
            port = Some(0);
            username.clear();
        }
        ca_cert_path = sanitize_imported_path(ca_cert_path);
        ssh_key_path = sanitize_imported_path(ssh_key_path);
        let has_password = !raw_pw.is_empty();
        let (password, password_decrypted) = if has_password {
            match try_decrypt_navicat(&raw_pw, prefer_v12) {
                Ok(dec) => (Some(dec), true),
                Err(_) => (None, false),
            }
        } else {
            (None, true)
        };
        raw_pw.zeroize();

        let mut ssh_raw_secret = match ssh_auth_type {
            SshAuthType::PrivateKey => raw_ssh_passphrase.clone(),
            SshAuthType::Password => raw_ssh_pw.clone(),
        };
        raw_ssh_pw.zeroize();
        raw_ssh_passphrase.zeroize();

        let ssh_secret = if ssh_enabled && !ssh_raw_secret.is_empty() {
            try_decrypt_navicat(&ssh_raw_secret, prefer_v12).ok()
        } else {
            None
        };
        ssh_raw_secret.zeroize();

        let group_name = attr_group
            .or_else(|| ancestor_group.map(str::to_string))
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty());

        Ok(ParsedNcxConnection {
            preview: NcxConnectionPreview {
                index,
                name: if name.is_empty() {
                    host.clone()
                } else {
                    name
                },
                group_name,
                db_type,
                original_type: orig_type,
                supported,
                host,
                port: port.unwrap_or(default_port),
                username,
                has_password,
                password_decrypted,
                tls_enabled,
                ssh_enabled,
                ssh_host,
            },
            password,
            ca_cert_path,
            ssh_port,
            ssh_username,
            ssh_auth_type,
            ssh_key_path,
            ssh_secret,
        })
    };

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) => {
                let tag = e.name().as_ref().to_string();
                if tag.eq_ignore_ascii_case("Connections") {
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref().eq_ignore_ascii_case("Ver")
                            || attr.key.as_ref().eq_ignore_ascii_case("Version")
                        {
                            if let Ok(v) = attr.normalized_value(XmlVersion::Implicit1_0) {
                                let trimmed = v.trim();
                                prefer_v12 = !(trimmed.starts_with("1.1") || trimmed.starts_with("11"));
                            }
                        }
                    }
                } else if tag.eq_ignore_ascii_case("Group") || tag.eq_ignore_ascii_case("Folder") {
                    if group_stack.len() >= MAX_GROUP_DEPTH {
                        return Err(AppError::InvalidInput(
                            "Navicat .ncx group nesting exceeds maximum depth (32)".into(),
                        ));
                    }
                    let mut gname = String::new();
                    for attr in e.attributes().flatten() {
                        let k = attr.key.as_ref();
                        if k.eq_ignore_ascii_case("Name") || k.eq_ignore_ascii_case("GroupName") {
                            if let Ok(v) = attr.normalized_value(XmlVersion::Implicit1_0) {
                                gname = v.trim().to_string();
                            }
                        }
                    }
                    group_stack.push(gname);
                } else if tag.eq_ignore_ascii_case("Connection") {
                    if out.len() >= MAX_NCX_CONNECTIONS {
                        return Err(AppError::InvalidInput(
                            "Navicat .ncx exceeds maximum allowed connections (2000)".into(),
                        ));
                    }
                    let joined: Vec<&str> = group_stack
                        .iter()
                        .map(String::as_str)
                        .filter(|s| !s.is_empty())
                        .collect();
                    let ancestor = if joined.is_empty() {
                        None
                    } else {
                        Some(joined.join(" / "))
                    };
                    let parsed = parse_elem(e, prefer_v12, out.len(), ancestor.as_deref())?;
                    out.push(parsed);
                }
            }
            Ok(Event::Empty(ref e)) => {
                let tag = e.name().as_ref().to_string();
                if tag.eq_ignore_ascii_case("Connection") {
                    if out.len() >= MAX_NCX_CONNECTIONS {
                        return Err(AppError::InvalidInput(
                            "Navicat .ncx exceeds maximum allowed connections (2000)".into(),
                        ));
                    }
                    let joined: Vec<&str> = group_stack
                        .iter()
                        .map(String::as_str)
                        .filter(|s| !s.is_empty())
                        .collect();
                    let ancestor = if joined.is_empty() {
                        None
                    } else {
                        Some(joined.join(" / "))
                    };
                    let parsed = parse_elem(e, prefer_v12, out.len(), ancestor.as_deref())?;
                    out.push(parsed);
                }
            }
            Ok(Event::End(ref e)) => {
                let tag = e.name().as_ref().to_string();
                if tag.eq_ignore_ascii_case("Group") || tag.eq_ignore_ascii_case("Folder") {
                    group_stack.pop();
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(AppError::InvalidInput(format!(
                    "Malformed .ncx XML at position {}: {e}",
                    reader.error_position()
                )));
            }
            _ => {}
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cipher::{BlockModeEncrypt, KeyIvInit};

    type Aes128CbcEnc = cbc::Encryptor<Aes128>;

    fn encrypt_navicat_12(plain: &str) -> String {
        let mut buf = plain.as_bytes().to_vec();
        let pad_len = 16 - (buf.len() % 16);
        let msg_len = buf.len();
        buf.resize(msg_len + pad_len, 0);
        let enc = Aes128CbcEnc::new(NAVICAT_12_KEY.into(), NAVICAT_12_IV.into());
        let ct = enc
            .encrypt_padded::<Pkcs7>(&mut buf, msg_len)
            .expect("encrypt");
        hex::encode_upper(ct)
    }

    #[test]
    fn decrypts_navicat_12_aes_vector() {
        let ct = encrypt_navicat_12("S3cr3t!Passw0rd");
        assert_eq!(decrypt_navicat_12(&ct).unwrap(), "S3cr3t!Passw0rd");
        assert!(decrypt_navicat_12("not-hex").is_err());
        assert!(decrypt_navicat_12("AABB").is_err());
    }

    #[test]
    fn decrypts_navicat_11_blowfish_vector() {
        let digest = Sha1::digest(NAVICAT_11_KEY_SEED);
        let cipher: Blowfish = Blowfish::new_from_slice(&digest[..20]).unwrap();
        let mut cur_iv = [0xffu8; 8];
        cipher.encrypt_block((&mut cur_iv).into());
        let plain = b"hello_navicat!";
        let mut ct = Vec::new();
        let full = plain.len() / 8;
        for i in 0..full {
            let p = &plain[i * 8..(i + 1) * 8];
            let mut block = [0u8; 8];
            for j in 0..8 {
                block[j] = p[j] ^ cur_iv[j];
            }
            cipher.encrypt_block((&mut block).into());
            for j in 0..8 {
                cur_iv[j] ^= block[j];
            }
            ct.extend_from_slice(&block);
        }
        let rem = plain.len() % 8;
        if rem > 0 {
            cipher.encrypt_block((&mut cur_iv).into());
            let tail = &plain[full * 8..];
            for j in 0..rem {
                ct.push(tail[j] ^ cur_iv[j]);
            }
        }
        let hex_ct = hex::encode_upper(ct);
        assert_eq!(decrypt_navicat_11(&hex_ct).unwrap(), "hello_navicat!");
    }

    #[test]
    fn parses_ncx_xml_with_mysql_mariadb_pg_sqlite_ssh_and_unsupported() {
        let mysql_pw = encrypt_navicat_12("db-secret-1");
        let ssh_pw = encrypt_navicat_12("ssh-secret-2");
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<Connections Ver="1.2">
  <Connection ConnectionName="Prod MySQL" ConnType="MYSQL" Host="10.0.0.5" Port="3306" UserName="app" Password="{mysql_pw}" SSL="true" SSL_CA="C:\ca.pem" SSH="true" SSH_Host="bastion.local" SSH_Port="2222" SSH_UserName="ops" SSH_Authtype="Password" SSH_Password="{ssh_pw}" />
  <Connection ConnectionName="Local Maria" ConnType="MARIADB" Host="127.0.0.1" Port="3307" UserName="root" Password="" />
  <Connection ConnectionName="Analytics PG" ConnType="PGSQL" Host="pg.internal" Port="5432" UserName="pg" Password="BADHEX" />
  <Connection ConnectionName="App SQLite" ConnType="SQLITE" DatabaseFileName="C:\data\app.db" />
  <Connection ConnectionName="Legacy Oracle" ConnType="ORACLE" Host="ora.internal" Port="1521" UserName="sys" />
  <Connection ConnectionName="Cache Redis" ConnType="REDIS" Host="redis.internal" Port="6379" />
</Connections>"#
        );

        let parsed = parse_ncx_str(&xml).unwrap();
        assert_eq!(parsed.len(), 6);

        assert_eq!(parsed[0].preview.name, "Prod MySQL");
        assert_eq!(parsed[0].preview.db_type.as_deref(), Some("mysql"));
        assert!(parsed[0].preview.supported);
        assert!(parsed[0].preview.password_decrypted);
        assert_eq!(parsed[0].password.as_deref(), Some("db-secret-1"));
        assert!(parsed[0].preview.tls_enabled);
        assert!(parsed[0].preview.ssh_enabled);
        assert_eq!(parsed[0].ssh_port, 2222);
        assert_eq!(parsed[0].ssh_secret.as_deref(), Some("ssh-secret-2"));

        assert_eq!(parsed[1].preview.db_type.as_deref(), Some("mariadb"));
        assert!(parsed[1].preview.supported);
        assert!(!parsed[1].preview.has_password);

        assert!(parsed[2].preview.supported);
        assert_eq!(parsed[2].preview.db_type.as_deref(), Some("postgres"));
        assert_eq!(parsed[2].preview.port, 5432);
        assert!(!parsed[2].preview.password_decrypted);
        assert!(parsed[2].password.is_none());

        assert!(parsed[3].preview.supported);
        assert_eq!(parsed[3].preview.db_type.as_deref(), Some("sqlite"));
        assert_eq!(parsed[3].preview.host, r"C:\data\app.db");
        assert_eq!(parsed[3].preview.port, 0);

        assert!(!parsed[4].preview.supported);
        assert!(parsed[4].preview.db_type.is_none());

        assert!(parsed[5].preview.supported);
        assert_eq!(parsed[5].preview.db_type.as_deref(), Some("redis"));
        assert_eq!(parsed[5].preview.port, 6379);
    }

    #[test]
    fn maps_clickhouse_mssql_and_mongodb_ncx_types() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Connections Ver="1.2">
  <Connection ConnectionName="CH" ConnType="CLICKHOUSE" Host="127.0.0.1" Port="8123" UserName="admin" />
  <Connection ConnectionName="MS" ConnType="MSSQL" Host="127.0.0.1" Port="1433" UserName="sa" />
  <Connection ConnectionName="MG" ConnType="MONGODB" Host="127.0.0.1" Port="27017" UserName="admin" />
</Connections>"#;
        let parsed = parse_ncx_str(xml).unwrap();
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].preview.db_type.as_deref(), Some("clickhouse"));
        assert!(parsed[0].preview.supported);
        assert_eq!(parsed[1].preview.db_type.as_deref(), Some("mssql"));
        assert!(parsed[1].preview.supported);
        assert_eq!(parsed[2].preview.db_type.as_deref(), Some("mongodb"));
        assert!(parsed[2].preview.supported);
    }

    #[test]
    fn preserves_group_from_attributes_and_nested_elements() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Connections Ver="1.2">
  <Connection ConnectionName="Flat Grouped" GroupName="Analytics" ConnType="MYSQL" Host="10.0.0.1" Port="3306" UserName="u" />
  <Group Name="Production">
    <Connection ConnectionName="Nested Primary" ConnType="PGSQL" Host="10.0.0.2" Port="5432" UserName="pg" />
    <Folder Name="Cache">
      <Connection ConnectionName="Nested Redis" ConnType="REDIS" Host="10.0.0.3" Port="6379" />
    </Folder>
    <Connection ConnectionName="Override Group" GroupName="Special" ConnType="MARIADB" Host="10.0.0.4" Port="3306" UserName="m" />
  </Group>
  <Connection ConnectionName="Ungrouped" ConnType="SQLITE" DatabaseFileName="test.db" />
</Connections>"#;

        let parsed = parse_ncx_str(xml).unwrap();
        assert_eq!(parsed.len(), 5);
        assert_eq!(parsed[0].preview.group_name.as_deref(), Some("Analytics"));
        assert_eq!(parsed[1].preview.group_name.as_deref(), Some("Production"));
        assert_eq!(parsed[2].preview.group_name.as_deref(), Some("Production / Cache"));
        assert_eq!(parsed[3].preview.group_name.as_deref(), Some("Special"));
        assert!(parsed[4].preview.group_name.is_none());
    }
}
