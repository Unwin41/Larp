//! /bin/bildir — masaüstünde bildirim gösterir: `bildir [-b BAŞLIK] MESAJ...`
//! Pencere açmadan masaüstü sunucusuna bağlanıp tek bir `Notify` iletisi yollar.

#![no_std]
#![no_main]

use larp::dil;
use gui::proto::{self, Msg};
use larp::local::Stream;
use larp::{String, cli};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("b");
    if a.help_requested() || a.free.is_empty() {
        cli::usage(dil!("bildir [-b BAŞLIK] MESAJ...\n  Masaüstünün sağ üst köşesinde kısa bir bildirim gösterir.", "bildir [-b TITLE] MESSAGE...\n  Shows a short notification in the top right corner of the desktop."));
        return if a.help_requested() { 0 } else { 2 };
    }
    let title = String::from(a.value('b').unwrap_or(dil!("Bildirim", "Notification")));
    let body = a.free.join(" ").replace('\n', " ");
    let sent = Stream::connect(proto::SOCKET).and_then(|s| s.write_all(&Msg::Notify { title, body }.encode()));
    match sent {
        Ok(()) => 0,
        Err(e) => cli::fail(dil!(larp::format!("masaüstüne ulaşılamadı: {} (masa çalışıyor mu?)" => "could not reach the desktop: {} (is masa running?)", e.describe()))),
    }
}
