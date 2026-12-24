//! Web tarayıcısının (`gez`) aygıttan bağımsız parçaları.
//!
//! - [`url`]: adres ayrıştırma, göreli adresler, uluslararası alan adları
//! - [`charset`]: karakter kümesi bulma ve çözme
//! - [`html`]: HTML ayrıştırıcı ve belge ağacı
//! - [`css`]: belgenin içindeki basit stil kuralları
//! - [`form`]: form alanları ve gönderim
//! - [`layout`]: belge ağacından biçimli metin satırları
//! - [`cookie`]: çerez kavanozu
//!
//! Hepsi yalnızca `core`/`alloc` kullanır ve birbirine `super::` ile bağlanır;
//! ana makine testleri bu dizini olduğu gibi derler.

pub mod charset;
pub mod cookie;
pub mod css;
pub mod form;
pub mod html;
pub mod layout;
pub mod url;
