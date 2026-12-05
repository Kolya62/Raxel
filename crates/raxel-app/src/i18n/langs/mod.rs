// SPDX-License-Identifier: GPL-3.0-or-later

//! Generated from per-language string lists.

mod de;
mod fr;
mod es;
mod it;
mod pt;
mod uk;
mod pl;
mod nl;
mod tr;
mod cs;
mod sk;
mod hu;
mod ro;
mod bg;
mod el;
mod sv;
mod da;
mod nb;
mod fi;
mod vi;
mod id;
mod hr;
mod sr;
mod bs;
mod sl;
mod lt;
mod lv;
mod et;
mod ca;
mod ms;
mod fil;
mod be;
mod kk;
mod sq;
mod mk;
mod az;
mod uz;
mod af;
mod sw;
mod eu;
mod gl;
mod is;
mod ja;
mod ko;
mod zh_hans;
mod zh_hant;

use super::{EN, Lang, Plural, RU};

pub static ALL: [Lang; 48] = [
    Lang { tag: "en", strings: &EN, plural: Plural::One, cjk: false },
    Lang { tag: "ru", strings: &RU, plural: Plural::EastSlavic, cjk: false },
    Lang { tag: "de", strings: &de::DE, plural: Plural::One, cjk: false },
    Lang { tag: "fr", strings: &fr::FR, plural: Plural::ZeroOne, cjk: false },
    Lang { tag: "es", strings: &es::ES, plural: Plural::One, cjk: false },
    Lang { tag: "it", strings: &it::IT, plural: Plural::One, cjk: false },
    Lang { tag: "pt", strings: &pt::PT, plural: Plural::ZeroOne, cjk: false },
    Lang { tag: "uk", strings: &uk::UK, plural: Plural::EastSlavic, cjk: false },
    Lang { tag: "pl", strings: &pl::PL, plural: Plural::Polish, cjk: false },
    Lang { tag: "nl", strings: &nl::NL, plural: Plural::One, cjk: false },
    Lang { tag: "tr", strings: &tr::TR, plural: Plural::None, cjk: false },
    Lang { tag: "cs", strings: &cs::CS, plural: Plural::Czech, cjk: false },
    Lang { tag: "sk", strings: &sk::SK, plural: Plural::Czech, cjk: false },
    Lang { tag: "hu", strings: &hu::HU, plural: Plural::One, cjk: false },
    Lang { tag: "ro", strings: &ro::RO, plural: Plural::Romanian, cjk: false },
    Lang { tag: "bg", strings: &bg::BG, plural: Plural::One, cjk: false },
    Lang { tag: "el", strings: &el::EL, plural: Plural::One, cjk: false },
    Lang { tag: "sv", strings: &sv::SV, plural: Plural::One, cjk: false },
    Lang { tag: "da", strings: &da::DA, plural: Plural::One, cjk: false },
    Lang { tag: "nb", strings: &nb::NB, plural: Plural::One, cjk: false },
    Lang { tag: "fi", strings: &fi::FI, plural: Plural::One, cjk: false },
    Lang { tag: "vi", strings: &vi::VI, plural: Plural::None, cjk: false },
    Lang { tag: "id", strings: &id::ID, plural: Plural::None, cjk: false },
    Lang { tag: "hr", strings: &hr::HR, plural: Plural::EastSlavic, cjk: false },
    Lang { tag: "sr", strings: &sr::SR, plural: Plural::EastSlavic, cjk: false },
    Lang { tag: "bs", strings: &bs::BS, plural: Plural::EastSlavic, cjk: false },
    Lang { tag: "sl", strings: &sl::SL, plural: Plural::Slovenian, cjk: false },
    Lang { tag: "lt", strings: &lt::LT, plural: Plural::Baltic, cjk: false },
    Lang { tag: "lv", strings: &lv::LV, plural: Plural::Baltic, cjk: false },
    Lang { tag: "et", strings: &et::ET, plural: Plural::One, cjk: false },
    Lang { tag: "ca", strings: &ca::CA, plural: Plural::One, cjk: false },
    Lang { tag: "ms", strings: &ms::MS, plural: Plural::None, cjk: false },
    Lang { tag: "fil", strings: &fil::FIL, plural: Plural::None, cjk: false },
    Lang { tag: "be", strings: &be::BE, plural: Plural::EastSlavic, cjk: false },
    Lang { tag: "kk", strings: &kk::KK, plural: Plural::None, cjk: false },
    Lang { tag: "sq", strings: &sq::SQ, plural: Plural::One, cjk: false },
    Lang { tag: "mk", strings: &mk::MK, plural: Plural::EndsInOne, cjk: false },
    Lang { tag: "az", strings: &az::AZ, plural: Plural::None, cjk: false },
    Lang { tag: "uz", strings: &uz::UZ, plural: Plural::None, cjk: false },
    Lang { tag: "af", strings: &af::AF, plural: Plural::One, cjk: false },
    Lang { tag: "sw", strings: &sw::SW, plural: Plural::One, cjk: false },
    Lang { tag: "eu", strings: &eu::EU, plural: Plural::One, cjk: false },
    Lang { tag: "gl", strings: &gl::GL, plural: Plural::One, cjk: false },
    Lang { tag: "is", strings: &is::IS, plural: Plural::EndsInOne, cjk: false },
    Lang { tag: "ja", strings: &ja::JA, plural: Plural::None, cjk: true },
    Lang { tag: "ko", strings: &ko::KO, plural: Plural::None, cjk: true },
    Lang { tag: "zh-hans", strings: &zh_hans::ZH_HANS, plural: Plural::None, cjk: true },
    Lang { tag: "zh-hant", strings: &zh_hant::ZH_HANT, plural: Plural::None, cjk: true },
];
