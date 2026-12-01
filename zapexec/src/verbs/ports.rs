// SPDX-License-Identifier: AGPL-3.0-only
//! 端口与 Unix socket 盘点。
//!
//! 
//! 直接解析 `/proc/net/tcp{,6}`、`/proc/net/udp{,6}`、`/proc/net/unix`
//!
//! 仅显示 LISTEN , 过滤掉 ESTABLISHED / TIME_WAIT 


use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::json;
use zap_proto::Response;

/// /proc/net/tcp{,6} 的 st 列：LISTEN
const TCP_LISTEN: u8 = 0x0A;
/// /proc/net/udp{,6} 的 st 列：CLOSE —— 数据报 socket 没 connect 过就是这个态，
/// 等价于「已绑定、在收包」，所以它才是 UDP 侧的"监听"。
const UDP_BOUND: u8 = 0x07;
/// /proc/net/unix 的 st 列：LISTENING
///
/// 不能用 flags 判监听 —— 实测 dbus 的监听 socket 是 `flags=00000000 st=03`，
/// 而它的客户端侧反而是 `flags=00010000 st=01`（那一位是 SO_PASSCRED）。
/// 按 flags 判会把每个 socket 都显示成"未监听"。
const UNIX_LISTEN: &str = "03";

/// 一个 socket 的归属进程
#[derive(Debug, Clone)]
struct Owner {
    pid: u32,
    name: String,
    user: String,
}

/// 读一个 /proc/net/* 表，返回解析后的行。
///
/// `v6` 决定 local_address 的十六进制按 4 字节还是 4 组 8 字符解析。
/// 返回 (本地地址, 本地端口, 状态码, inode)。
fn read_net_table(path: &str, v6: bool) -> Vec<(String, u16, u8, u64)> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        // 内核没编译 IPv6 时 /proc/net/tcp6 不存在，这不是错误，少一张表而已
        Err(_) => return Vec::new(),
    };
    let mut rows = Vec::new();
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        // sl local_address rem_address st tx:rx tr:tm->when retrnsmt uid timeout inode
        if cols.len() < 10 {
            continue;
        }
        let Some((addr, port)) = parse_local_address(cols[1], v6) else {
            continue;
        };
        let Ok(st) = u8::from_str_radix(cols[3], 16) else {
            continue;
        };
        let Ok(inode) = cols[9].parse::<u64>() else {
            continue;
        };
        rows.push((addr, port, st, inode));
    }
    rows
}

/// 解析 `local_address` 列，形如 `850BA8C0:0044` / `0000...0000:0016`。
///
/// IPv4 的 4 字节是**小端**：`850BA8C0` → C0.A8.0B.85 → 192.168.11.133。
/// IPv6 是 4 个 32 位字，每个字内部小端、字之间大端顺序。
fn parse_local_address(s: &str, v6: bool) -> Option<(String, u16)> {
    let (hex, port_hex) = s.split_once(':')?;
    let port = u16::from_str_radix(port_hex, 16).ok()?;
    if v6 {
        if hex.len() != 32 {
            return None;
        }
        let mut octets = [0u8; 16];
        for (i, chunk) in hex.as_bytes().chunks(8).enumerate() {
            let word = u32::from_str_radix(std::str::from_utf8(chunk).ok()?, 16).ok()?;
            octets[i * 4..(i + 1) * 4].copy_from_slice(&word.to_le_bytes());
        }
        Some((std::net::Ipv6Addr::from(octets).to_string(), port))
    } else {
        if hex.len() != 8 {
            return None;
        }
        let word = u32::from_str_radix(hex, 16).ok()?;
        let b = word.to_le_bytes();
        Some((format!("{}.{}.{}.{}", b[0], b[1], b[2], b[3]), port))
    }
}

/// uid → 登录名。查不到就返回 None，由调用方回落成显示 uid 数字。
fn user_name(uid: u32) -> Option<String> {
    let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
    for line in passwd.lines() {
        let cols: Vec<&str> = line.split(':').collect();
        if cols.len() >= 4 && cols[2] == uid.to_string() {
            return Some(cols[0].to_string());
        }
    }
    None
}

/// inode → 归属进程。
///
/// 只查 `wanted` 里的 inode：全量遍历 /proc/*/fd 要上万次 syscall，先按需要的
/// inode 集合筛，命中够了就停。
///
/// 读不到某个进程的 fd 目录（权限、或进程刚退出）直接跳过 —— 归属留空比猜错好，
/// 把一个 socket 挂到无关进程上，会让人按错误的 PID 去 kill。
fn socket_owners(wanted: &HashSet<u64>) -> HashMap<u64, Owner> {
    let mut map = HashMap::new();
    if wanted.is_empty() {
        return map;
    }
    let Ok(proc_dir) = std::fs::read_dir("/proc") else {
        return map;
    };
    for entry in proc_dir.flatten() {
        if map.len() == wanted.len() {
            break;
        }
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let fd_dir = Path::new("/proc")
            .join(name.to_str().unwrap_or(""))
            .join("fd");
        let Ok(fds) = std::fs::read_dir(&fd_dir) else {
            continue;
        };
        for fd in fds.flatten() {
            let Ok(link) = std::fs::read_link(fd.path()) else {
                continue;
            };
            let Some(link) = link.to_str() else { continue };
            let Some(rest) = link.strip_prefix("socket:[") else {
                continue;
            };
            let Some(inode_str) = rest.strip_suffix(']') else {
                continue;
            };
            let Ok(inode) = inode_str.parse::<u64>() else {
                continue;
            };
            // 不在此 break：一个进程常常同时持有多个监听 socket（sshd 的 v4/v6、
            // nginx 的 80/443），命中一个就跳出会让它后面的 fd 全部漏掉，实测少 3 个归属。
            if wanted.contains(&inode) && !map.contains_key(&inode) {
                map.insert(inode, read_owner(pid));
            }
        }
    }
    map
}

/// 进程名与所属用户。comm 带换行，status 的 Uid 行是 `Uid:\t0\t0\t0\t0`。
fn read_owner(pid: u32) -> Owner {
    let dir = Path::new("/proc").join(pid.to_string());
    let comm = std::fs::read_to_string(dir.join("comm"))
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let uid = std::fs::read_to_string(dir.join("status"))
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("Uid:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse::<u32>().ok())
        })
        .unwrap_or(u32::MAX);
    let user = if uid == u32::MAX {
        String::new()
    } else {
        user_name(uid).unwrap_or_else(|| uid.to_string())
    };
    Owner {
        pid,
        name: comm,
        user,
    }
}

/// 列出本机 TCP 监听端口与已绑定的 UDP 端口。
pub async fn list() -> Response {
    tokio::task::spawn_blocking(|| {
        let mut items: Vec<serde_json::Value> = Vec::new();
        let mut inodes: HashSet<u64> = HashSet::new();

        // (文件, 是否 IPv6, 协议名, 需要保留的状态)
        let tables = [
            ("/proc/net/tcp", false, "tcp", TCP_LISTEN),
            ("/proc/net/tcp6", true, "tcp6", TCP_LISTEN),
            ("/proc/net/udp", false, "udp", UDP_BOUND),
            ("/proc/net/udp6", true, "udp6", UDP_BOUND),
        ];
        let mut rows: Vec<(&'static str, String, u16, u64)> = Vec::new();
        for (path, v6, proto, want) in tables {
            for (addr, port, st, inode) in read_net_table(path, v6) {
                // 只认那个"在听"的态；其余状态说明这是个已连出去的连接，不是开着的口
                if st != want || port == 0 {
                    continue;
                }
                rows.push((proto, addr, port, inode));
                inodes.insert(inode);
            }
        }

        let owners = socket_owners(&inodes);
        rows.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.cmp(b.0)));
        for (proto, addr, port, inode) in rows {
            let owner = owners.get(&inode);
            items.push(json!({
                "proto": proto,
                "address": addr,
                "port": port,
                "pid": owner.map(|o| o.pid).unwrap_or(0),
                "process": owner.map(|o| o.name.clone()).unwrap_or_default(),
                "user": owner.map(|o| o.user.clone()).unwrap_or_default(),
            }));
        }
        Response::ok("ok", Some(json!({ "ports": items })))
    })
    .await
    .unwrap_or_else(|e| Response::err(-1, format!("任务执行失败: {e}")))
}

/// /proc/net/unix 一行的关键字段。
struct UnixLine<'a> {
    /// Type 列原始十六进制（0001/0002/0005）
    kind_field: &'a str,
    /// St 列原始十六进制，`03` 才是 LISTENING
    state: &'a str,
    inode: &'a str,
    /// 可能为空（匿名 socket），也可能含空格
    path: &'a str,
}

/// 拆 /proc/net/unix 的一行。
fn parse_unix_line<'a>(line: &'a str) -> Option<UnixLine<'a>> {
    let mut rest = line.trim_start();
    let mut cols = [""; 7];
    for slot in cols.iter_mut() {
        let token = rest.split_whitespace().next()?;
        *slot = token;
        let idx = rest.find(token)? + token.len();
        rest = rest[idx..].trim_start();
    }
    Some(UnixLine {
        kind_field: cols[4],
        state: cols[5],
        inode: cols[6],
        path: rest.trim_end(),
    })
}

/// 列出本机 Unix socket。
pub async fn unix_list() -> Response {
    tokio::task::spawn_blocking(|| {
        let text = match std::fs::read_to_string("/proc/net/unix") {
            Ok(t) => t,
            Err(e) => return Response::err(-1, format!("读取 /proc/net/unix 失败: {e}")),
        };
        // 同一个 path 会有多条：监听 socket 一条，每个连上它的对端各一条。
        // 实测 /run/systemd/journal/stdout 出现 9 行、dbus 系统总线 5 行，逐条列等于噪音，
        // 所以按 (path, kind) 合成一项，对端数量单独给一列。
        #[derive(Default)]
        struct Group {
            listening: bool,
            // 归属优先取监听 socket 的 inode：客户端那条会指向错误的进程
            listen_inode: u64,
            first_inode: u64,
            peers: usize,
        }
        let mut groups: HashMap<(String, String), Group> = HashMap::new();
        let mut inodes: HashSet<u64> = HashSet::new();
        for line in text.lines().skip(1) {
            // Num RefCount Protocol Flags Type St Inode Path
            let Some(row) = parse_unix_line(line) else {
                continue;
            };
            // 匿名 socket 没有可连的地址，列出来只会淹没真正有路径的那些
            if row.path.is_empty() {
                continue;
            }
            let Ok(inode) = row.inode.parse::<u64>() else {
                continue;
            };
            let kind = match row.kind_field {
                "0001" => "stream",
                "0002" => "dgram",
                "0005" => "seqpacket",
                other => other,
            };
            inodes.insert(inode);
            let g = groups
                .entry((row.path.to_string(), kind.to_string()))
                .or_default();
            if g.first_inode == 0 {
                g.first_inode = inode;
            }
            if row.state == UNIX_LISTEN {
                g.listening = true;
                if g.listen_inode == 0 {
                    g.listen_inode = inode;
                }
            } else {
                g.peers += 1;
            }
        }
        let owners = socket_owners(&inodes);
        let mut items: Vec<serde_json::Value> = groups
            .into_iter()
            .map(|((path, kind), g)| {
                let inode = if g.listen_inode != 0 {
                    g.listen_inode
                } else {
                    g.first_inode
                };
                let owner = owners.get(&inode);
                json!({
                    "path": path,
                    "kind": kind,
                    "listening": g.listening,
                    "peers": g.peers,
                    "pid": owner.map(|o| o.pid).unwrap_or(0),
                    "process": owner.map(|o| o.name.clone()).unwrap_or_default(),
                    "user": owner.map(|o| o.user.clone()).unwrap_or_default(),
                })
            })
            .collect();
        // 在听的排前面：用户找的是"哪个服务挂在这个 socket 上"，纯对端连接是次要信息
        items.sort_by(|a, b| {
            b["listening"]
                .as_bool()
                .unwrap_or(false)
                .cmp(&a["listening"].as_bool().unwrap_or(false))
                .then_with(|| {
                    a["path"]
                        .as_str()
                        .unwrap_or("")
                        .cmp(b["path"].as_str().unwrap_or(""))
                })
        });
        Response::ok("ok", Some(json!({ "sockets": items })))
    })
    .await
    .unwrap_or_else(|e| Response::err(-1, format!("任务执行失败: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv4_local_address_is_little_endian() {
        // 实测自 /proc/net/udp：850BA8C0:0044 → 192.168.11.133:68
        assert_eq!(
            parse_local_address("850BA8C0:0044", false),
            Some(("192.168.11.133".to_string(), 68))
        );
        assert_eq!(
            parse_local_address("00000000:0A67", false),
            Some(("0.0.0.0".to_string(), 2663))
        );
        assert_eq!(
            parse_local_address("0100007F:1F90", false),
            Some(("127.0.0.1".to_string(), 8080))
        );
    }

    #[test]
    fn ipv6_wildcard_and_loopback() {
        assert_eq!(
            parse_local_address("00000000000000000000000000000000:0016", true),
            Some(("::".to_string(), 22))
        );
        assert_eq!(
            parse_local_address("0000000000000000FFFF00000100007F:0050", true).map(|(_, p)| p),
            Some(80)
        );
    }

    #[test]
    fn rejects_malformed_address_column() {
        assert_eq!(parse_local_address("nothex:0050", false), None);
        assert_eq!(parse_local_address("00000000", false), None);
        assert_eq!(parse_local_address("0000000000:0050", true), None);
    }

    #[test]
    fn parses_a_real_tcp_listen_row() {
        // 取自本机 /proc/net/tcp 第二行
        let line = "   0: 00000000:0A67 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 1366331 1 0000000082e39aa3 100 0 0 10 0";
        let cols: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(cols[3], "0A");
        assert_eq!(cols[9], "1366331");
        assert_eq!(
            parse_local_address(cols[1], false),
            Some(("0.0.0.0".to_string(), 2663))
        );
    }

    #[test]
    fn unix_listen_is_told_by_state_column_not_flags() {
        // 取自本机 /proc/net/unix 的真实两行：同一个路径，一条在听、一条是客户端。
        // inode 前是两个空格 —— 内核按列宽对齐，splitn 会在这里切出空串让字段错位。
        let listen = "000000000b2dbe7c: 00000003 00000000 00000000 0001 03  4917 /run/dbus/system_bus_socket";
        let peer = "00000000563e7dde: 00000002 00000000 00010000 0001 01  4841 /run/dbus/system_bus_socket";

        let l = parse_unix_line(listen).unwrap();
        let p = parse_unix_line(peer).unwrap();
        assert_eq!(l.path, "/run/dbus/system_bus_socket");
        assert_eq!(l.inode, "4917");
        assert_eq!(l.state, UNIX_LISTEN);
        assert_eq!(p.state, "01");
        assert_eq!(l.kind_field, "0001");
        // 客户端的 flags 反而更高（那一位是 SO_PASSCRED），监听的那条是 0 —— 只能看 st 列
        let flags =
            |line: &str| u64::from_str_radix(line.split_whitespace().nth(3).unwrap(), 16).unwrap();
        assert_eq!(flags(listen), 0);
        assert_ne!(flags(peer), 0);
    }

    #[test]
    fn unix_anonymous_row_has_no_path() {
        let line = "0000000011f8c342: 00000003 00000000 00000000 0001 03 1344931";
        let row = parse_unix_line(line).unwrap();
        assert_eq!(row.inode, "1344931");
        // 无路径 → 匿名 socket，被过滤掉
        assert_eq!(row.path, "");
    }

    #[test]
    fn unix_path_with_space_survives_parse() {
        let line = "00000000: 00000001 00000000 00000000 0002 03 42 /tmp/my agent.sock";
        let row = parse_unix_line(line).unwrap();
        assert_eq!(row.kind_field, "0002");
        assert_eq!(row.inode, "42");
        assert_eq!(row.path, "/tmp/my agent.sock");
    }

    #[test]
    fn unix_abstract_namespace_path_is_kept() {
        // 长 inode 会把对齐空格吃掉，抽象命名空间路径以 @ 开头，不是文件
        let line = "0000000000000001: 00000002 00000000 00000000 0002 01 123456789 @abstract-ns";
        let row = parse_unix_line(line).unwrap();
        assert_eq!(row.inode, "123456789");
        assert_eq!(row.path, "@abstract-ns");
    }
}
