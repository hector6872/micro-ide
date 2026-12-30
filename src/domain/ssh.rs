//! SSH config host discovery and remote terminal connection state.

use std::{fs, path::PathBuf};

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SshHostEntry {
    pub alias: String,
    pub detail: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum RemoteTermState {
    Selecting,
    EnteringHost,
    Connected { host: String },
    Local,
    Exited { host: String, code: u32 },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RemoteHostHit {
    Host(usize),
    Custom,
    Local,
}


pub fn parse_ssh_config_str(content: &str) -> Vec<SshHostEntry> {
    let mut entries: Vec<SshHostEntry> = Vec::new();
    let mut current_aliases: Vec<String> = Vec::new();
    let mut current_hostname: Option<String> = None;
    let mut current_user: Option<String> = None;

    let flush_block = |entries: &mut Vec<SshHostEntry>,
                       aliases: &mut Vec<String>,
                       hostname: &mut Option<String>,
                       user: &mut Option<String>| {
        if aliases.is_empty() {
            *hostname = None;
            *user = None;
            return;
        }
        let detail = match (user.take(), hostname.take()) {
            (Some(u), Some(h)) => Some(format!("{u}@{h}")),
            (None, Some(h)) => Some(h),
            (Some(u), None) => Some(format!("{u}@")),
            (None, None) => None,
        };
        for alias in aliases.drain(..) {
            if !entries.iter().any(|e| e.alias == alias) {
                let block_detail = detail
                    .as_ref()
                    .filter(|d| d.as_str() != alias.as_str())
                    .cloned();
                entries.push(SshHostEntry {
                    alias,
                    detail: block_detail,
                });
            }
        }
    };

    for raw_line in content.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(keyword) = parts.next() else {
            continue;
        };
        let rest: Vec<&str> = parts.collect();
        if rest.is_empty() {
            continue;
        }
        if keyword.eq_ignore_ascii_case("Host") {
            flush_block(
                &mut entries,
                &mut current_aliases,
                &mut current_hostname,
                &mut current_user,
            );
            for pat in rest {
                if !pat.contains('*') && !pat.contains('?') && !pat.starts_with('!') {
                    current_aliases.push(pat.to_string());
                }
            }
        } else if keyword.eq_ignore_ascii_case("Match") {
            flush_block(
                &mut entries,
                &mut current_aliases,
                &mut current_hostname,
                &mut current_user,
            );
        } else if keyword.eq_ignore_ascii_case("HostName") {
            if current_hostname.is_none() {
                current_hostname = Some(rest[0].to_string());
            }
        } else if keyword.eq_ignore_ascii_case("User") && current_user.is_none() {
            current_user = Some(rest[0].to_string());
        }
    }
    flush_block(
        &mut entries,
        &mut current_aliases,
        &mut current_hostname,
        &mut current_user,
    );
    entries
}

pub fn load_ssh_config_hosts() -> Vec<SshHostEntry> {
    let home = std::env::var("HOME")
        .ok()
        .or_else(|| std::env::var("USERPROFILE").ok());
    let Some(home) = home else {
        return Vec::new();
    };
    let path = PathBuf::from(home).join(".ssh").join("config");
    match fs::read_to_string(path) {
        Ok(content) => parse_ssh_config_str(&content),
        Err(_) => Vec::new(),
    }
}

