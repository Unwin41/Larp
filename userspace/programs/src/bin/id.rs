//! /bin/id — kullanıcı ve grup kimliklerini gösterir.
//!
//!   id         uid=1000(larp) gid=1000(larp) gruplar=1000(larp),10(wheel)
//!   id -u      1000      (-n ile ad)
//!   id -g / -G

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;
use alloc::vec::Vec;
use larp::users;
use larp::{cli, eprintln, println};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    if a.help_requested() {
        dil!(println!("kullanım: id [-u | -g | -G] [-n] [kullanıcı]" => "usage: id [-u | -g | -G] [-n] [user]"));
        return 0;
    }
    let (uid, euid, gid, egid, groups): (u32, u32, u32, u32, Vec<u32>) = match a.free.first() {
        Some(name) => match users::user_by_name(name) {
            Some(u) => {
                let mut g = alloc::vec![u.gid];
                g.extend(users::supplementary_groups(&u.name).into_iter().filter(|x| *x != u.gid));
                (u.uid, u.uid, u.gid, u.gid, g)
            }
            None => {
                dil!(eprintln!("id: {name}: böyle bir kullanıcı yok" => "id: {name}: no such user"));
                return 1;
            }
        },
        None => {
            let c = users::creds();
            let mut g = alloc::vec![c.egid];
            g.extend(c.groups[..c.ngroups as usize].iter().copied().filter(|x| *x != c.egid));
            (c.uid, c.euid, c.gid, c.egid, g)
        }
    };
    let n = a.has('n');
    let un = |u: u32| if n { users::user_name(u) } else { larp::format!("{u}") };
    let gn = |g: u32| if n { users::group_name(g) } else { larp::format!("{g}") };
    if a.has('u') {
        println!("{}", un(euid));
    } else if a.has('g') {
        println!("{}", gn(egid));
    } else if a.has('G') {
        println!("{}", groups.iter().map(|g| gn(*g)).collect::<Vec<_>>().join(" "));
    } else {
        let mut s = larp::format!("uid={uid}({}) gid={gid}({})", users::user_name(uid), users::group_name(gid));
        if euid != uid {
            s.push_str(&larp::format!(" euid={euid}({})", users::user_name(euid)));
        }
        if egid != gid {
            s.push_str(&larp::format!(" egid={egid}({})", users::group_name(egid)));
        }
        let list: Vec<String> = groups.iter().map(|g| larp::format!("{g}({})", users::group_name(*g))).collect();
        s.push_str(&dil!(larp::format!(" gruplar={}" => " groups={}", list.join(","))));
        println!("{s}");
    }
    0
}
