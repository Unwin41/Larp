//! Web tarayıcılarının (`gez`, `tarayici`) aygıttan bağımsız parçaları.
//!
//! - [`url`]: adres ayrıştırma, göreli adresler, uluslararası alan adları
//! - [`charset`]: karakter kümesi bulma ve çözme
//! - [`html`]: HTML ayrıştırıcı ve belge ağacı
//! - [`dom`]: belge ağacını değiştirme, HTML'e geri yazma (betikler için)
//! - [`selector`]: CSS seçicileri
//! - [`css`]: metin görünümünün basit stil kuralları
//! - [`form`]: form alanları ve gönderim
//! - [`layout`]: belge ağacından biçimli metin satırları
//! - [`cookie`]: çerez kavanozu
//!
//! Grafik görünüm: [`style`] (kurallar → hesaplanmış stil; renkler [`color`]),
//! [`boxes`] (kutu ağacı), [`flow`] (piksel yerleşimi), [`paint`] (çizim
//! listesi) sırasıyla çalışır.
//!
//! [`fonts`]: sayfanın getirdiği yazı tipleri (`@font-face`).
//!
//! [`computed`]: hesaplanmış stilin CSS metni (`getComputedStyle`).
//!
//! Hepsi yalnızca `core`/`alloc` kullanır ve birbirine `super::` ile bağlanır;
//! ana makine testleri bu dizini olduğu gibi derler.

pub mod boxes;
pub mod charset;
pub mod color;
pub mod computed;
pub mod cookie;
pub mod css;
pub mod dom;
pub mod flow;
pub mod fonts;
pub mod form;
pub mod html;
pub mod layout;
pub mod motion;
pub mod num;
pub mod paint;
pub mod selector;
pub mod style;
pub mod url;
