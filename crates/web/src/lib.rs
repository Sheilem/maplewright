//! Browser (wasm) shell for maple-engine. Drives the same platform-free core as the native
//! window: `client::ui::LoginScreen` for the front end and `client::Game` in-game.
//!
//! The browser cannot open raw TCP, so the v83 protocol runs over a WebSocket to `wsproxy`,
//! which relays bytes verbatim to the server. All protocol logic stays in `crates/net`, shared
//! with the native shell. Input comes from real DOM events, so text entry, Tab and Enter all
//! behave correctly (unlike minifb, which dropped most of them).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use wasm_bindgen::{Clamped, JsCast};
use web_sys::{
    BinaryType, CanvasRenderingContext2d, HtmlCanvasElement, ImageData, KeyboardEvent, MessageEvent,
    MouseEvent, WebSocket, XmlHttpRequest,
};

use client::ui::{
    CharAction, CharRow, CharSelect, FrontEnd, LoginAction, LoginScreen, UiAssets, WorldAction,
    WorldRow, WorldSelect, VIEW_CHAR, VIEW_WORLD,
};
use client::{decode_png, Game, VH, VW};
use net::proto;

// ---- map + character assets (baked in for now) ----
static FG: &[u8] = include_bytes!("../assets/mushroom_fg.png");
static FH: &str = include_str!("../assets/mushroom.fh");
static BGTXT: &str = include_str!("../assets/bg.txt");
static BG_FILES: &[(&str, &[u8])] = &[
    ("bg_0.png", include_bytes!("../assets/bg_0.png")),
    ("bg_1.png", include_bytes!("../assets/bg_1.png")),
    ("bg_2.png", include_bytes!("../assets/bg_2.png")),
    ("bg_3.png", include_bytes!("../assets/bg_3.png")),
    ("bg_4.png", include_bytes!("../assets/bg_4.png")),
    ("bg_5.png", include_bytes!("../assets/bg_5.png")),
];
static CHARTXT: &str = include_str!("../assets/char/char.txt");
static CHAR_FILES: &[(&str, &[u8])] = &[
    ("stand1_0.png", include_bytes!("../assets/char/stand1_0.png")),
    ("stand1_1.png", include_bytes!("../assets/char/stand1_1.png")),
    ("stand1_2.png", include_bytes!("../assets/char/stand1_2.png")),
    ("walk1_0.png", include_bytes!("../assets/char/walk1_0.png")),
    ("walk1_1.png", include_bytes!("../assets/char/walk1_1.png")),
    ("walk1_2.png", include_bytes!("../assets/char/walk1_2.png")),
    ("walk1_3.png", include_bytes!("../assets/char/walk1_3.png")),
    ("jump_0.png", include_bytes!("../assets/char/jump_0.png")),
];

// ---- login screen UI assets ----
static UITXT: &str = include_str!("../assets/ui/ui.txt");

static UI_FILES: &[(&str, &[u8])] = &[
    ("btcharnew_disabled.png", include_bytes!("../assets/ui/btcharnew_disabled.png")),
    ("btcharnew_mouseOver.png", include_bytes!("../assets/ui/btcharnew_mouseOver.png")),
    ("btcharnew_normal.png", include_bytes!("../assets/ui/btcharnew_normal.png")),
    ("btcharnew_pressed.png", include_bytes!("../assets/ui/btcharnew_pressed.png")),
    ("btdelete_disabled.png", include_bytes!("../assets/ui/btdelete_disabled.png")),
    ("btdelete_mouseOver.png", include_bytes!("../assets/ui/btdelete_mouseOver.png")),
    ("btdelete_normal.png", include_bytes!("../assets/ui/btdelete_normal.png")),
    ("btdelete_pressed.png", include_bytes!("../assets/ui/btdelete_pressed.png")),
    ("btexit_disabled.png", include_bytes!("../assets/ui/btexit_disabled.png")),
    ("btexit_mouseOver.png", include_bytes!("../assets/ui/btexit_mouseOver.png")),
    ("btexit_normal.png", include_bytes!("../assets/ui/btexit_normal.png")),
    ("btexit_pressed.png", include_bytes!("../assets/ui/btexit_pressed.png")),
    ("btgoworld_disabled.png", include_bytes!("../assets/ui/btgoworld_disabled.png")),
    ("btgoworld_mouseOver.png", include_bytes!("../assets/ui/btgoworld_mouseOver.png")),
    ("btgoworld_normal.png", include_bytes!("../assets/ui/btgoworld_normal.png")),
    ("btgoworld_normal_1.png", include_bytes!("../assets/ui/btgoworld_normal_1.png")),
    ("btgoworld_normal_2.png", include_bytes!("../assets/ui/btgoworld_normal_2.png")),
    ("btgoworld_normal_3.png", include_bytes!("../assets/ui/btgoworld_normal_3.png")),
    ("btgoworld_pressed.png", include_bytes!("../assets/ui/btgoworld_pressed.png")),
    ("bthomepage_disabled.png", include_bytes!("../assets/ui/bthomepage_disabled.png")),
    ("bthomepage_mouseOver.png", include_bytes!("../assets/ui/bthomepage_mouseOver.png")),
    ("bthomepage_normal.png", include_bytes!("../assets/ui/bthomepage_normal.png")),
    ("bthomepage_pressed.png", include_bytes!("../assets/ui/bthomepage_pressed.png")),
    ("btidlost_disabled.png", include_bytes!("../assets/ui/btidlost_disabled.png")),
    ("btidlost_mouseOver.png", include_bytes!("../assets/ui/btidlost_mouseOver.png")),
    ("btidlost_normal.png", include_bytes!("../assets/ui/btidlost_normal.png")),
    ("btidlost_pressed.png", include_bytes!("../assets/ui/btidlost_pressed.png")),
    ("btidsave_disabled.png", include_bytes!("../assets/ui/btidsave_disabled.png")),
    ("btidsave_mouseOver.png", include_bytes!("../assets/ui/btidsave_mouseOver.png")),
    ("btidsave_normal.png", include_bytes!("../assets/ui/btidsave_normal.png")),
    ("btidsave_pressed.png", include_bytes!("../assets/ui/btidsave_pressed.png")),
    ("btlogin_disabled.png", include_bytes!("../assets/ui/btlogin_disabled.png")),
    ("btlogin_mouseOver.png", include_bytes!("../assets/ui/btlogin_mouseOver.png")),
    ("btlogin_normal.png", include_bytes!("../assets/ui/btlogin_normal.png")),
    ("btlogin_pressed.png", include_bytes!("../assets/ui/btlogin_pressed.png")),
    ("btnew_disabled.png", include_bytes!("../assets/ui/btnew_disabled.png")),
    ("btnew_mouseOver.png", include_bytes!("../assets/ui/btnew_mouseOver.png")),
    ("btnew_normal.png", include_bytes!("../assets/ui/btnew_normal.png")),
    ("btnew_pressed.png", include_bytes!("../assets/ui/btnew_pressed.png")),
    ("btpwlost_disabled.png", include_bytes!("../assets/ui/btpwlost_disabled.png")),
    ("btpwlost_mouseOver.png", include_bytes!("../assets/ui/btpwlost_mouseOver.png")),
    ("btpwlost_normal.png", include_bytes!("../assets/ui/btpwlost_normal.png")),
    ("btpwlost_pressed.png", include_bytes!("../assets/ui/btpwlost_pressed.png")),
    ("btquit_disabled.png", include_bytes!("../assets/ui/btquit_disabled.png")),
    ("btquit_mouseOver.png", include_bytes!("../assets/ui/btquit_mouseOver.png")),
    ("btquit_normal.png", include_bytes!("../assets/ui/btquit_normal.png")),
    ("btquit_pressed.png", include_bytes!("../assets/ui/btquit_pressed.png")),
    ("btselect_disabled.png", include_bytes!("../assets/ui/btselect_disabled.png")),
    ("btselect_mouseOver.png", include_bytes!("../assets/ui/btselect_mouseOver.png")),
    ("btselect_normal.png", include_bytes!("../assets/ui/btselect_normal.png")),
    ("btselect_pressed.png", include_bytes!("../assets/ui/btselect_pressed.png")),
    ("btstart2_disabled.png", include_bytes!("../assets/ui/btstart2_disabled.png")),
    ("btstart2_mouseOver.png", include_bytes!("../assets/ui/btstart2_mouseOver.png")),
    ("btstart2_normal.png", include_bytes!("../assets/ui/btstart2_normal.png")),
    ("btstart2_pressed.png", include_bytes!("../assets/ui/btstart2_pressed.png")),
    ("btstart_disabled.png", include_bytes!("../assets/ui/btstart_disabled.png")),
    ("btstart_mouseOver.png", include_bytes!("../assets/ui/btstart_mouseOver.png")),
    ("btstart_normal.png", include_bytes!("../assets/ui/btstart_normal.png")),
    ("btstart_pressed.png", include_bytes!("../assets/ui/btstart_pressed.png")),
    ("btviewall_disabled.png", include_bytes!("../assets/ui/btviewall_disabled.png")),
    ("btviewall_mouseOver.png", include_bytes!("../assets/ui/btviewall_mouseOver.png")),
    ("btviewall_normal.png", include_bytes!("../assets/ui/btviewall_normal.png")),
    ("btviewall_pressed.png", include_bytes!("../assets/ui/btviewall_pressed.png")),
    ("btviewchoice_disabled.png", include_bytes!("../assets/ui/btviewchoice_disabled.png")),
    ("btviewchoice_mouseOver.png", include_bytes!("../assets/ui/btviewchoice_mouseOver.png")),
    ("btviewchoice_normal.png", include_bytes!("../assets/ui/btviewchoice_normal.png")),
    ("btviewchoice_pressed.png", include_bytes!("../assets/ui/btviewchoice_pressed.png")),
    ("btworld_0_disabled.png", include_bytes!("../assets/ui/btworld_0_disabled.png")),
    ("btworld_0_mouseOver.png", include_bytes!("../assets/ui/btworld_0_mouseOver.png")),
    ("btworld_0_normal.png", include_bytes!("../assets/ui/btworld_0_normal.png")),
    ("btworld_0_pressed.png", include_bytes!("../assets/ui/btworld_0_pressed.png")),
    ("btworld_10_disabled.png", include_bytes!("../assets/ui/btworld_10_disabled.png")),
    ("btworld_10_mouseOver.png", include_bytes!("../assets/ui/btworld_10_mouseOver.png")),
    ("btworld_10_normal.png", include_bytes!("../assets/ui/btworld_10_normal.png")),
    ("btworld_10_pressed.png", include_bytes!("../assets/ui/btworld_10_pressed.png")),
    ("btworld_11_disabled.png", include_bytes!("../assets/ui/btworld_11_disabled.png")),
    ("btworld_11_mouseOver.png", include_bytes!("../assets/ui/btworld_11_mouseOver.png")),
    ("btworld_11_normal.png", include_bytes!("../assets/ui/btworld_11_normal.png")),
    ("btworld_11_pressed.png", include_bytes!("../assets/ui/btworld_11_pressed.png")),
    ("btworld_12_disabled.png", include_bytes!("../assets/ui/btworld_12_disabled.png")),
    ("btworld_12_mouseOver.png", include_bytes!("../assets/ui/btworld_12_mouseOver.png")),
    ("btworld_12_normal.png", include_bytes!("../assets/ui/btworld_12_normal.png")),
    ("btworld_12_pressed.png", include_bytes!("../assets/ui/btworld_12_pressed.png")),
    ("btworld_13_disabled.png", include_bytes!("../assets/ui/btworld_13_disabled.png")),
    ("btworld_13_mouseOver.png", include_bytes!("../assets/ui/btworld_13_mouseOver.png")),
    ("btworld_13_normal.png", include_bytes!("../assets/ui/btworld_13_normal.png")),
    ("btworld_13_pressed.png", include_bytes!("../assets/ui/btworld_13_pressed.png")),
    ("btworld_14_disabled.png", include_bytes!("../assets/ui/btworld_14_disabled.png")),
    ("btworld_14_mouseOver.png", include_bytes!("../assets/ui/btworld_14_mouseOver.png")),
    ("btworld_14_normal.png", include_bytes!("../assets/ui/btworld_14_normal.png")),
    ("btworld_14_pressed.png", include_bytes!("../assets/ui/btworld_14_pressed.png")),
    ("btworld_15_disabled.png", include_bytes!("../assets/ui/btworld_15_disabled.png")),
    ("btworld_15_mouseOver.png", include_bytes!("../assets/ui/btworld_15_mouseOver.png")),
    ("btworld_15_normal.png", include_bytes!("../assets/ui/btworld_15_normal.png")),
    ("btworld_15_pressed.png", include_bytes!("../assets/ui/btworld_15_pressed.png")),
    ("btworld_16_disabled.png", include_bytes!("../assets/ui/btworld_16_disabled.png")),
    ("btworld_16_mouseOver.png", include_bytes!("../assets/ui/btworld_16_mouseOver.png")),
    ("btworld_16_normal.png", include_bytes!("../assets/ui/btworld_16_normal.png")),
    ("btworld_16_pressed.png", include_bytes!("../assets/ui/btworld_16_pressed.png")),
    ("btworld_17_disabled.png", include_bytes!("../assets/ui/btworld_17_disabled.png")),
    ("btworld_17_mouseOver.png", include_bytes!("../assets/ui/btworld_17_mouseOver.png")),
    ("btworld_17_normal.png", include_bytes!("../assets/ui/btworld_17_normal.png")),
    ("btworld_17_pressed.png", include_bytes!("../assets/ui/btworld_17_pressed.png")),
    ("btworld_18_disabled.png", include_bytes!("../assets/ui/btworld_18_disabled.png")),
    ("btworld_18_mouseOver.png", include_bytes!("../assets/ui/btworld_18_mouseOver.png")),
    ("btworld_18_normal.png", include_bytes!("../assets/ui/btworld_18_normal.png")),
    ("btworld_18_pressed.png", include_bytes!("../assets/ui/btworld_18_pressed.png")),
    ("btworld_19_disabled.png", include_bytes!("../assets/ui/btworld_19_disabled.png")),
    ("btworld_19_mouseOver.png", include_bytes!("../assets/ui/btworld_19_mouseOver.png")),
    ("btworld_19_normal.png", include_bytes!("../assets/ui/btworld_19_normal.png")),
    ("btworld_19_pressed.png", include_bytes!("../assets/ui/btworld_19_pressed.png")),
    ("btworld_1_disabled.png", include_bytes!("../assets/ui/btworld_1_disabled.png")),
    ("btworld_1_mouseOver.png", include_bytes!("../assets/ui/btworld_1_mouseOver.png")),
    ("btworld_1_normal.png", include_bytes!("../assets/ui/btworld_1_normal.png")),
    ("btworld_1_pressed.png", include_bytes!("../assets/ui/btworld_1_pressed.png")),
    ("btworld_20_disabled.png", include_bytes!("../assets/ui/btworld_20_disabled.png")),
    ("btworld_20_mouseOver.png", include_bytes!("../assets/ui/btworld_20_mouseOver.png")),
    ("btworld_20_normal.png", include_bytes!("../assets/ui/btworld_20_normal.png")),
    ("btworld_20_pressed.png", include_bytes!("../assets/ui/btworld_20_pressed.png")),
    ("btworld_2_disabled.png", include_bytes!("../assets/ui/btworld_2_disabled.png")),
    ("btworld_2_mouseOver.png", include_bytes!("../assets/ui/btworld_2_mouseOver.png")),
    ("btworld_2_normal.png", include_bytes!("../assets/ui/btworld_2_normal.png")),
    ("btworld_2_pressed.png", include_bytes!("../assets/ui/btworld_2_pressed.png")),
    ("btworld_3_disabled.png", include_bytes!("../assets/ui/btworld_3_disabled.png")),
    ("btworld_3_mouseOver.png", include_bytes!("../assets/ui/btworld_3_mouseOver.png")),
    ("btworld_3_normal.png", include_bytes!("../assets/ui/btworld_3_normal.png")),
    ("btworld_3_pressed.png", include_bytes!("../assets/ui/btworld_3_pressed.png")),
    ("btworld_4_disabled.png", include_bytes!("../assets/ui/btworld_4_disabled.png")),
    ("btworld_4_mouseOver.png", include_bytes!("../assets/ui/btworld_4_mouseOver.png")),
    ("btworld_4_normal.png", include_bytes!("../assets/ui/btworld_4_normal.png")),
    ("btworld_4_pressed.png", include_bytes!("../assets/ui/btworld_4_pressed.png")),
    ("btworld_5_disabled.png", include_bytes!("../assets/ui/btworld_5_disabled.png")),
    ("btworld_5_mouseOver.png", include_bytes!("../assets/ui/btworld_5_mouseOver.png")),
    ("btworld_5_normal.png", include_bytes!("../assets/ui/btworld_5_normal.png")),
    ("btworld_5_pressed.png", include_bytes!("../assets/ui/btworld_5_pressed.png")),
    ("btworld_6_disabled.png", include_bytes!("../assets/ui/btworld_6_disabled.png")),
    ("btworld_6_mouseOver.png", include_bytes!("../assets/ui/btworld_6_mouseOver.png")),
    ("btworld_6_normal.png", include_bytes!("../assets/ui/btworld_6_normal.png")),
    ("btworld_6_pressed.png", include_bytes!("../assets/ui/btworld_6_pressed.png")),
    ("btworld_7_disabled.png", include_bytes!("../assets/ui/btworld_7_disabled.png")),
    ("btworld_7_mouseOver.png", include_bytes!("../assets/ui/btworld_7_mouseOver.png")),
    ("btworld_7_normal.png", include_bytes!("../assets/ui/btworld_7_normal.png")),
    ("btworld_7_pressed.png", include_bytes!("../assets/ui/btworld_7_pressed.png")),
    ("btworld_8_disabled.png", include_bytes!("../assets/ui/btworld_8_disabled.png")),
    ("btworld_8_mouseOver.png", include_bytes!("../assets/ui/btworld_8_mouseOver.png")),
    ("btworld_8_normal.png", include_bytes!("../assets/ui/btworld_8_normal.png")),
    ("btworld_8_pressed.png", include_bytes!("../assets/ui/btworld_8_pressed.png")),
    ("btworld_9_disabled.png", include_bytes!("../assets/ui/btworld_9_disabled.png")),
    ("btworld_9_mouseOver.png", include_bytes!("../assets/ui/btworld_9_mouseOver.png")),
    ("btworld_9_normal.png", include_bytes!("../assets/ui/btworld_9_normal.png")),
    ("btworld_9_pressed.png", include_bytes!("../assets/ui/btworld_9_pressed.png")),
    ("btworld_e_disabled.png", include_bytes!("../assets/ui/btworld_e_disabled.png")),
    ("btworld_e_mouseOver.png", include_bytes!("../assets/ui/btworld_e_mouseOver.png")),
    ("btworld_e_normal.png", include_bytes!("../assets/ui/btworld_e_normal.png")),
    ("btworld_e_pressed.png", include_bytes!("../assets/ui/btworld_e_pressed.png")),
    ("btworld_t0_disabled.png", include_bytes!("../assets/ui/btworld_t0_disabled.png")),
    ("btworld_t0_mouseOver.png", include_bytes!("../assets/ui/btworld_t0_mouseOver.png")),
    ("btworld_t0_normal.png", include_bytes!("../assets/ui/btworld_t0_normal.png")),
    ("btworld_t0_pressed.png", include_bytes!("../assets/ui/btworld_t0_pressed.png")),
    ("btworld_t1_disabled.png", include_bytes!("../assets/ui/btworld_t1_disabled.png")),
    ("btworld_t1_mouseOver.png", include_bytes!("../assets/ui/btworld_t1_mouseOver.png")),
    ("btworld_t1_normal.png", include_bytes!("../assets/ui/btworld_t1_normal.png")),
    ("btworld_t1_pressed.png", include_bytes!("../assets/ui/btworld_t1_pressed.png")),
    ("btworld_t20_disabled.png", include_bytes!("../assets/ui/btworld_t20_disabled.png")),
    ("btworld_t20_mouseOver.png", include_bytes!("../assets/ui/btworld_t20_mouseOver.png")),
    ("btworld_t20_normal.png", include_bytes!("../assets/ui/btworld_t20_normal.png")),
    ("btworld_t20_pressed.png", include_bytes!("../assets/ui/btworld_t20_pressed.png")),
    ("btwselect_disabled.png", include_bytes!("../assets/ui/btwselect_disabled.png")),
    ("btwselect_mouseOver.png", include_bytes!("../assets/ui/btwselect_mouseOver.png")),
    ("btwselect_normal.png", include_bytes!("../assets/ui/btwselect_normal.png")),
    ("btwselect_pressed.png", include_bytes!("../assets/ui/btwselect_pressed.png")),
    ("channel_0_disabled.png", include_bytes!("../assets/ui/channel_0_disabled.png")),
    ("channel_0_normal.png", include_bytes!("../assets/ui/channel_0_normal.png")),
    ("channel_10_disabled.png", include_bytes!("../assets/ui/channel_10_disabled.png")),
    ("channel_10_normal.png", include_bytes!("../assets/ui/channel_10_normal.png")),
    ("channel_11_disabled.png", include_bytes!("../assets/ui/channel_11_disabled.png")),
    ("channel_11_normal.png", include_bytes!("../assets/ui/channel_11_normal.png")),
    ("channel_12_disabled.png", include_bytes!("../assets/ui/channel_12_disabled.png")),
    ("channel_12_normal.png", include_bytes!("../assets/ui/channel_12_normal.png")),
    ("channel_13_disabled.png", include_bytes!("../assets/ui/channel_13_disabled.png")),
    ("channel_13_normal.png", include_bytes!("../assets/ui/channel_13_normal.png")),
    ("channel_14_disabled.png", include_bytes!("../assets/ui/channel_14_disabled.png")),
    ("channel_14_normal.png", include_bytes!("../assets/ui/channel_14_normal.png")),
    ("channel_15_disabled.png", include_bytes!("../assets/ui/channel_15_disabled.png")),
    ("channel_15_normal.png", include_bytes!("../assets/ui/channel_15_normal.png")),
    ("channel_16_disabled.png", include_bytes!("../assets/ui/channel_16_disabled.png")),
    ("channel_16_normal.png", include_bytes!("../assets/ui/channel_16_normal.png")),
    ("channel_17_disabled.png", include_bytes!("../assets/ui/channel_17_disabled.png")),
    ("channel_17_normal.png", include_bytes!("../assets/ui/channel_17_normal.png")),
    ("channel_18_disabled.png", include_bytes!("../assets/ui/channel_18_disabled.png")),
    ("channel_18_normal.png", include_bytes!("../assets/ui/channel_18_normal.png")),
    ("channel_19_disabled.png", include_bytes!("../assets/ui/channel_19_disabled.png")),
    ("channel_19_normal.png", include_bytes!("../assets/ui/channel_19_normal.png")),
    ("channel_1_disabled.png", include_bytes!("../assets/ui/channel_1_disabled.png")),
    ("channel_1_normal.png", include_bytes!("../assets/ui/channel_1_normal.png")),
    ("channel_2_disabled.png", include_bytes!("../assets/ui/channel_2_disabled.png")),
    ("channel_2_normal.png", include_bytes!("../assets/ui/channel_2_normal.png")),
    ("channel_3_disabled.png", include_bytes!("../assets/ui/channel_3_disabled.png")),
    ("channel_3_normal.png", include_bytes!("../assets/ui/channel_3_normal.png")),
    ("channel_4_disabled.png", include_bytes!("../assets/ui/channel_4_disabled.png")),
    ("channel_4_normal.png", include_bytes!("../assets/ui/channel_4_normal.png")),
    ("channel_5_disabled.png", include_bytes!("../assets/ui/channel_5_disabled.png")),
    ("channel_5_normal.png", include_bytes!("../assets/ui/channel_5_normal.png")),
    ("channel_6_disabled.png", include_bytes!("../assets/ui/channel_6_disabled.png")),
    ("channel_6_normal.png", include_bytes!("../assets/ui/channel_6_normal.png")),
    ("channel_7_disabled.png", include_bytes!("../assets/ui/channel_7_disabled.png")),
    ("channel_7_normal.png", include_bytes!("../assets/ui/channel_7_normal.png")),
    ("channel_8_disabled.png", include_bytes!("../assets/ui/channel_8_disabled.png")),
    ("channel_8_normal.png", include_bytes!("../assets/ui/channel_8_normal.png")),
    ("channel_9_disabled.png", include_bytes!("../assets/ui/channel_9_disabled.png")),
    ("channel_9_normal.png", include_bytes!("../assets/ui/channel_9_normal.png")),
    ("charinfo.png", include_bytes!("../assets/ui/charinfo.png")),
    ("chbackgrn.png", include_bytes!("../assets/ui/chbackgrn.png")),
    ("check_0.png", include_bytes!("../assets/ui/check_0.png")),
    ("check_1.png", include_bytes!("../assets/ui/check_1.png")),
    ("chevent_0.png", include_bytes!("../assets/ui/chevent_0.png")),
    ("chevent_1.png", include_bytes!("../assets/ui/chevent_1.png")),
    ("chevent_10.png", include_bytes!("../assets/ui/chevent_10.png")),
    ("chevent_11.png", include_bytes!("../assets/ui/chevent_11.png")),
    ("chevent_2.png", include_bytes!("../assets/ui/chevent_2.png")),
    ("chevent_3.png", include_bytes!("../assets/ui/chevent_3.png")),
    ("chevent_4.png", include_bytes!("../assets/ui/chevent_4.png")),
    ("chevent_5.png", include_bytes!("../assets/ui/chevent_5.png")),
    ("chevent_6.png", include_bytes!("../assets/ui/chevent_6.png")),
    ("chevent_7.png", include_bytes!("../assets/ui/chevent_7.png")),
    ("chevent_8.png", include_bytes!("../assets/ui/chevent_8.png")),
    ("chevent_9.png", include_bytes!("../assets/ui/chevent_9.png")),
    ("chgauge.png", include_bytes!("../assets/ui/chgauge.png")),
    ("chselect_0.png", include_bytes!("../assets/ui/chselect_0.png")),
    ("chselect_1.png", include_bytes!("../assets/ui/chselect_1.png")),
    ("chselect_2.png", include_bytes!("../assets/ui/chselect_2.png")),
    ("chselect_3.png", include_bytes!("../assets/ui/chselect_3.png")),
    ("csaura_0.png", include_bytes!("../assets/ui/csaura_0.png")),
    ("csaura_1.png", include_bytes!("../assets/ui/csaura_1.png")),
    ("csaura_2.png", include_bytes!("../assets/ui/csaura_2.png")),
    ("csaura_3.png", include_bytes!("../assets/ui/csaura_3.png")),
    ("csaura_4.png", include_bytes!("../assets/ui/csaura_4.png")),
    ("csaura_5.png", include_bytes!("../assets/ui/csaura_5.png")),
    ("csbeam_0.png", include_bytes!("../assets/ui/csbeam_0.png")),
    ("csbeam_1.png", include_bytes!("../assets/ui/csbeam_1.png")),
    ("csbeam_2.png", include_bytes!("../assets/ui/csbeam_2.png")),
    ("csbeam_3.png", include_bytes!("../assets/ui/csbeam_3.png")),
    ("csbeam_4.png", include_bytes!("../assets/ui/csbeam_4.png")),
    ("cshalo.png", include_bytes!("../assets/ui/cshalo.png")),
    ("csring_0.png", include_bytes!("../assets/ui/csring_0.png")),
    ("csring_1.png", include_bytes!("../assets/ui/csring_1.png")),
    ("csring_2.png", include_bytes!("../assets/ui/csring_2.png")),
    ("csring_3.png", include_bytes!("../assets/ui/csring_3.png")),
    ("csring_4.png", include_bytes!("../assets/ui/csring_4.png")),
    ("csring_5.png", include_bytes!("../assets/ui/csring_5.png")),
    ("csring_6.png", include_bytes!("../assets/ui/csring_6.png")),
    ("csring_7.png", include_bytes!("../assets/ui/csring_7.png")),
    ("cursor.png", include_bytes!("../assets/ui/cursor.png")),
    ("cursor_over_0.png", include_bytes!("../assets/ui/cursor_over_0.png")),
    ("cursor_over_1.png", include_bytes!("../assets/ui/cursor_over_1.png")),
    ("cursor_over_2.png", include_bytes!("../assets/ui/cursor_over_2.png")),
    ("cursor_over_3.png", include_bytes!("../assets/ui/cursor_over_3.png")),
    ("cursor_over_4.png", include_bytes!("../assets/ui/cursor_over_4.png")),
    ("cursor_over_5.png", include_bytes!("../assets/ui/cursor_over_5.png")),
    ("cursor_over_6.png", include_bytes!("../assets/ui/cursor_over_6.png")),
    ("frame.png", include_bytes!("../assets/ui/frame.png")),
    ("frontbg.png", include_bytes!("../assets/ui/frontbg.png")),
    ("iconjob_0.png", include_bytes!("../assets/ui/iconjob_0.png")),
    ("iconjob_1.png", include_bytes!("../assets/ui/iconjob_1.png")),
    ("iconjob_2.png", include_bytes!("../assets/ui/iconjob_2.png")),
    ("iconjob_3.png", include_bytes!("../assets/ui/iconjob_3.png")),
    ("iconjob_4.png", include_bytes!("../assets/ui/iconjob_4.png")),
    ("iconnew.png", include_bytes!("../assets/ui/iconnew.png")),
    ("loginbg.png", include_bytes!("../assets/ui/loginbg.png")),
    ("loginlocation.png", include_bytes!("../assets/ui/loginlocation.png")),
    ("nametag_0.png", include_bytes!("../assets/ui/nametag_0.png")),
    ("nametag_1.png", include_bytes!("../assets/ui/nametag_1.png")),
    ("nametag_2.png", include_bytes!("../assets/ui/nametag_2.png")),
    ("pagel.png", include_bytes!("../assets/ui/pagel.png")),
    ("pager.png", include_bytes!("../assets/ui/pager.png")),
    ("scroll_csclose_0.png", include_bytes!("../assets/ui/scroll_csclose_0.png")),
    ("scroll_csclose_1.png", include_bytes!("../assets/ui/scroll_csclose_1.png")),
    ("scroll_csclose_2.png", include_bytes!("../assets/ui/scroll_csclose_2.png")),
    ("scroll_csclose_3.png", include_bytes!("../assets/ui/scroll_csclose_3.png")),
    ("scroll_csopen_0.png", include_bytes!("../assets/ui/scroll_csopen_0.png")),
    ("scroll_csopen_1.png", include_bytes!("../assets/ui/scroll_csopen_1.png")),
    ("scroll_csopen_2.png", include_bytes!("../assets/ui/scroll_csopen_2.png")),
    ("scroll_csopen_3.png", include_bytes!("../assets/ui/scroll_csopen_3.png")),
    ("scroll_wsclose_0.png", include_bytes!("../assets/ui/scroll_wsclose_0.png")),
    ("scroll_wsclose_1.png", include_bytes!("../assets/ui/scroll_wsclose_1.png")),
    ("scroll_wsclose_2.png", include_bytes!("../assets/ui/scroll_wsclose_2.png")),
    ("scroll_wsclose_3.png", include_bytes!("../assets/ui/scroll_wsclose_3.png")),
    ("scroll_wsopen_0.png", include_bytes!("../assets/ui/scroll_wsopen_0.png")),
    ("scroll_wsopen_1.png", include_bytes!("../assets/ui/scroll_wsopen_1.png")),
    ("scroll_wsopen_2.png", include_bytes!("../assets/ui/scroll_wsopen_2.png")),
    ("scroll_wsopen_3.png", include_bytes!("../assets/ui/scroll_wsopen_3.png")),
    ("selectworld.png", include_bytes!("../assets/ui/selectworld.png")),
    ("signboard.png", include_bytes!("../assets/ui/signboard.png")),
    ("step_1.png", include_bytes!("../assets/ui/step_1.png")),
    ("step_2.png", include_bytes!("../assets/ui/step_2.png")),
    ("step_3.png", include_bytes!("../assets/ui/step_3.png")),
    ("step_4.png", include_bytes!("../assets/ui/step_4.png")),
    ("step_5.png", include_bytes!("../assets/ui/step_5.png")),
    ("title.png", include_bytes!("../assets/ui/title.png")),
    ("titlefx_0_0.png", include_bytes!("../assets/ui/titlefx_0_0.png")),
    ("titlefx_0_1.png", include_bytes!("../assets/ui/titlefx_0_1.png")),
    ("titlefx_0_2.png", include_bytes!("../assets/ui/titlefx_0_2.png")),
    ("titlefx_1_0.png", include_bytes!("../assets/ui/titlefx_1_0.png")),
    ("titlefx_1_1.png", include_bytes!("../assets/ui/titlefx_1_1.png")),
    ("titlefx_2_0.png", include_bytes!("../assets/ui/titlefx_2_0.png")),
    ("titlefx_2_1.png", include_bytes!("../assets/ui/titlefx_2_1.png")),
    ("titlefx_2_2.png", include_bytes!("../assets/ui/titlefx_2_2.png")),
    ("titlefx_3_0.png", include_bytes!("../assets/ui/titlefx_3_0.png")),
    ("titlefx_3_1.png", include_bytes!("../assets/ui/titlefx_3_1.png")),
    ("titlefx_4_0.png", include_bytes!("../assets/ui/titlefx_4_0.png")),
    ("titlefx_4_1.png", include_bytes!("../assets/ui/titlefx_4_1.png")),
    ("titlefx_5_0.png", include_bytes!("../assets/ui/titlefx_5_0.png")),
    ("titlefx_5_1.png", include_bytes!("../assets/ui/titlefx_5_1.png")),
    ("titlefx_5_2.png", include_bytes!("../assets/ui/titlefx_5_2.png")),
    ("world_0.png", include_bytes!("../assets/ui/world_0.png")),
    ("world_1.png", include_bytes!("../assets/ui/world_1.png")),
    ("world_10.png", include_bytes!("../assets/ui/world_10.png")),
    ("world_11.png", include_bytes!("../assets/ui/world_11.png")),
    ("world_12.png", include_bytes!("../assets/ui/world_12.png")),
    ("world_13.png", include_bytes!("../assets/ui/world_13.png")),
    ("world_14.png", include_bytes!("../assets/ui/world_14.png")),
    ("world_15.png", include_bytes!("../assets/ui/world_15.png")),
    ("world_16.png", include_bytes!("../assets/ui/world_16.png")),
    ("world_17.png", include_bytes!("../assets/ui/world_17.png")),
    ("world_18.png", include_bytes!("../assets/ui/world_18.png")),
    ("world_19.png", include_bytes!("../assets/ui/world_19.png")),
    ("world_2.png", include_bytes!("../assets/ui/world_2.png")),
    ("world_20.png", include_bytes!("../assets/ui/world_20.png")),
    ("world_3.png", include_bytes!("../assets/ui/world_3.png")),
    ("world_4.png", include_bytes!("../assets/ui/world_4.png")),
    ("world_5.png", include_bytes!("../assets/ui/world_5.png")),
    ("world_6.png", include_bytes!("../assets/ui/world_6.png")),
    ("world_7.png", include_bytes!("../assets/ui/world_7.png")),
    ("world_8.png", include_bytes!("../assets/ui/world_8.png")),
    ("world_9.png", include_bytes!("../assets/ui/world_9.png")),
    ("world_t0.png", include_bytes!("../assets/ui/world_t0.png")),
    ("world_t1.png", include_bytes!("../assets/ui/world_t1.png")),
    ("world_t20.png", include_bytes!("../assets/ui/world_t20.png")),
];

fn decode_all(files: &[(&str, &[u8])]) -> Vec<(String, i32, i32, Vec<u8>)> {
    files
        .iter()
        .map(|(n, b)| {
            let (w, h, rgba) = decode_png(b);
            (n.to_string(), w, h, rgba)
        })
        .collect()
}

#[derive(Default)]
struct Input {
    left: bool,
    right: bool,
    down: bool,
    jump: bool,
    /// Latched attack press; consumed once per swing so holding the key does not spam.
    attack: bool,
    typed: Vec<char>,
    backspace: usize,
    tab: bool,
    enter: bool,
    del: bool,
    mx: i32,
    my: i32,
    click: bool,
    mouse_down: bool,
}
impl Input {
    fn dir(&self) -> f64 {
        if self.right {
            1.0
        } else if self.left {
            -1.0
        } else {
            0.0
        }
    }
}

/// Wire DOM keyboard and mouse events into the shared `Input`. Extracted so the frame loop
/// below stays readable now that it drives four screens rather than one.
fn install_input(
    window: &web_sys::Window,
    _document: &web_sys::Document,
    canvas: &HtmlCanvasElement,
    input: &Rc<RefCell<Input>>,
) -> Result<(), JsValue> {
    // ---- keyboard: real DOM key events ----
    {
        let input = input.clone();
        let cb = Closure::wrap(Box::new(move |e: KeyboardEvent| {
            let mut i = input.borrow_mut();
            let key = e.key();
            match key.as_str() {
                "ArrowLeft" => {
                    i.left = true;
                    e.prevent_default();
                }
                "ArrowRight" => {
                    i.right = true;
                    e.prevent_default();
                }
                "ArrowDown" => {
                    i.down = true;
                    e.prevent_default();
                }
                "Alt" | " " | "z" | "Z" => {
                    if !e.repeat() {
                        i.jump = true;
                    }
                    e.prevent_default();
                }
                // Control is MapleStory's default attack key.
                "Control" | "x" | "X" => {
                    if !e.repeat() {
                        i.attack = true;
                    }
                    e.prevent_default();
                }
                "Backspace" => {
                    i.backspace += 1;
                    e.prevent_default();
                }
                "Tab" => {
                    i.tab = true;
                    e.prevent_default();
                }
                "Enter" => {
                    i.enter = true;
                    e.prevent_default();
                }
                "Delete" => i.del = true,
                _ => {}
            }
            // printable characters (DOM gives us this directly - minifb never did)
            let mut ch = key.chars();
            if let (Some(c), None) = (ch.next(), ch.next()) {
                if !c.is_control() && !e.ctrl_key() && !e.meta_key() {
                    i.typed.push(c);
                }
            }
        }) as Box<dyn FnMut(KeyboardEvent)>);
        window.add_event_listener_with_callback("keydown", cb.as_ref().unchecked_ref())?;
        cb.forget();
    }
    {
        let input = input.clone();
        let cb = Closure::wrap(Box::new(move |e: KeyboardEvent| {
            let mut i = input.borrow_mut();
            match e.key().as_str() {
                "ArrowLeft" => i.left = false,
                "ArrowRight" => i.right = false,
                "ArrowDown" => i.down = false,
                _ => {}
            }
        }) as Box<dyn FnMut(KeyboardEvent)>);
        window.add_event_listener_with_callback("keyup", cb.as_ref().unchecked_ref())?;
        cb.forget();
    }

    // ---- mouse: canvas-relative, corrected for CSS scaling ----
    {
        let input = input.clone();
        let canvas2 = canvas.clone();
        let cb = Closure::wrap(Box::new(move |e: MouseEvent| {
            let r = canvas2.get_bounding_client_rect();
            let sx = VW as f64 / r.width().max(1.0);
            let sy = VH as f64 / r.height().max(1.0);
            let mut i = input.borrow_mut();
            i.mx = ((e.client_x() as f64 - r.left()) * sx) as i32;
            i.my = ((e.client_y() as f64 - r.top()) * sy) as i32;
        }) as Box<dyn FnMut(MouseEvent)>);
        canvas.add_event_listener_with_callback("mousemove", cb.as_ref().unchecked_ref())?;
        cb.forget();
    }
    {
        let input = input.clone();
        let cb = Closure::wrap(Box::new(move |_e: MouseEvent| {
            let mut i = input.borrow_mut();
            i.click = true;
            i.mouse_down = true;
        }) as Box<dyn FnMut(MouseEvent)>);
        canvas.add_event_listener_with_callback("mousedown", cb.as_ref().unchecked_ref())?;
        cb.forget();
    }
    {
        let input = input.clone();
        let cb = Closure::wrap(Box::new(move |_e: MouseEvent| {
            input.borrow_mut().mouse_down = false;
        }) as Box<dyn FnMut(MouseEvent)>);
        window.add_event_listener_with_callback("mouseup", cb.as_ref().unchecked_ref())?;
        cb.forget();
    }
    Ok(())
}

/// How far through the front-end flow the connection has got. The WebSocket is event-driven,
/// so the frame loop polls this state machine instead of blocking anywhere.
#[derive(PartialEq, Clone, Copy, Debug)]
enum Stage {
    Idle,
    /// Waiting for the login server's handshake, then sending LOGIN_PASSWORD.
    Handshake,
    AwaitLogin,
    /// Logged in; the world list has arrived and the world screen is up.
    Worlds,
    AwaitChars,
    /// The character list has arrived and the character screen is up.
    Chars,
    AwaitMigrate,
    /// Connected to the channel server, waiting for its handshake.
    ChanHandshake,
    AwaitField,
    InGame,
    Failed,
}

/// One v83 connection (login server, then channel server) over a WebSocket to `wsproxy`.
struct Net {
    ws: Option<WebSocket>,
    rx: Rc<RefCell<Vec<u8>>>,
    stage: Rc<RefCell<Stage>>,
    send: Option<net::Cipher>,
    recv: Option<net::Cipher>,
    version: u16,
    user: String,
    pass: String,
    /// `ws://<host>:8081` - the port is appended per connection.
    proxy: String,
    pub worlds: Vec<proto::World>,
    pub chars: Vec<proto::CharEntry>,
    world: u8,
    channel: u8,
    char_id: i32,
    /// Filled in from SET_FIELD - notably the map the server actually put us in.
    pub spawn: Option<proto::SetField>,
    /// Map events seen since the last drain.
    pub events: Vec<MapEvent>,
    /// Total exp gained this session, for the status line.
    pub exp_gained: i64,
    /// Live character sheet, kept current from STAT_CHANGED.
    pub sheet: Sheet,
    /// Mesos carried, from SET_FIELD then STAT_CHANGED.
    pub meso: i32,
    /// Skills the character knows.
    pub skills: Vec<proto::SkillEntry>,
    /// Everything the character is carrying.
    pub items: Vec<proto::Item>,

    /// Last position reported to the server, so identical updates are not re-sent.
    last_pos: Option<client::NetPos>,
    /// Seconds since the last MOVE_PLAYER.
    since_move: f64,
}

/// The character's live stats, as the server reports them.
#[derive(Default, Clone, Copy)]
pub struct Sheet {
    pub level: i32,
    pub hp: i32,
    pub max_hp: i32,
    pub mp: i32,
    pub max_mp: i32,
    pub exp: i32,
    pub meso: i32,
}

/// What the server said about the map.
pub enum MapEvent {
    MobSpawn(proto::MobSpawn),
    MobKill(i32),
    /// The server took a monster's movement back off us.
    MobRelease(i32),
    MobHp(i32, u8),
    Drop(proto::Drop),
    DropGone(i32),
    Exp(i32),
    LevelUp(i32),
    PlayerSpawn(proto::PlayerSpawn),
    PlayerMove(i32, i16, i16),
    PlayerLeave(i32),
}

impl Net {
    fn new(proxy: String) -> Net {
        Net {
            ws: None,
            rx: Rc::new(RefCell::new(Vec::new())),
            stage: Rc::new(RefCell::new(Stage::Idle)),
            send: None,
            recv: None,
            version: 83,
            user: String::new(),
            pass: String::new(),
            proxy,
            worlds: Vec::new(),
            chars: Vec::new(),
            world: 0,
            channel: 0,
            char_id: 0,
            spawn: None,
            events: Vec::new(),
            exp_gained: 0,
            sheet: Sheet::default(),
            meso: 0,
            skills: Vec::new(),
            items: Vec::new(),

            last_pos: None,
            since_move: 0.0,
        }
    }

    fn stage(&self) -> Stage {
        *self.stage.borrow()
    }

    /// Open a WebSocket to the proxy for a given server port. The proxy reads the TCP target
    /// port straight off the path, so the channel migration only needs the port number.
    fn open(&mut self, port: u16) -> Result<(), String> {
        self.rx.borrow_mut().clear();
        self.send = None;
        self.recv = None;
        let url = format!("{}/{}", self.proxy, port);
        let ws = WebSocket::new(&url).map_err(|e| format!("{e:?}"))?;
        ws.set_binary_type(BinaryType::Arraybuffer);

        let rx = self.rx.clone();
        let onmsg = Closure::wrap(Box::new(move |e: MessageEvent| {
            if let Ok(buf) = e.data().dyn_into::<js_sys::ArrayBuffer>() {
                let arr = js_sys::Uint8Array::new(&buf);
                rx.borrow_mut().extend_from_slice(&arr.to_vec());
            }
        }) as Box<dyn FnMut(MessageEvent)>);
        ws.set_onmessage(Some(onmsg.as_ref().unchecked_ref()));
        onmsg.forget();

        let stage = self.stage.clone();
        let onerr = Closure::wrap(Box::new(move |_e: web_sys::Event| {
            *stage.borrow_mut() = Stage::Failed;
        }) as Box<dyn FnMut(web_sys::Event)>);
        ws.set_onerror(Some(onerr.as_ref().unchecked_ref()));
        onerr.forget();

        self.ws = Some(ws);
        Ok(())
    }

    fn start_login(&mut self, user: &str, pass: &str) -> Result<(), String> {
        self.user = user.to_string();
        self.pass = pass.to_string();
        self.open(8500)?;
        *self.stage.borrow_mut() = Stage::Handshake;
        Ok(())
    }

    /// Frame, encrypt and send one packet.
    fn send_packet(&mut self, op: u16, payload: &[u8]) -> bool {
        let Some(send) = self.send.as_mut() else { return false };
        let mut body: Vec<u8> = op.to_le_bytes().to_vec();
        body.extend_from_slice(payload);
        let hdr = net::encode_header(body.len(), send.iv, self.version, true);
        send.encrypt(&mut body);
        let mut wire = hdr.to_vec();
        wire.extend_from_slice(&body);
        match &self.ws {
            Some(ws) => ws.send_with_u8_array(&wire).is_ok(),
            None => false,
        }
    }

    /// Pull one whole decrypted packet out of the receive buffer, if a full one has arrived.
    ///
    /// PING is answered here and never returned: the server runs a 30 second all-idle timeout
    /// and drops the connection if nothing comes back, which would strand the account in a
    /// "already logged in" state. Keeping it at this level means every stage stays alive
    /// without each one having to remember.
    fn next_packet(&mut self) -> Option<(u16, Vec<u8>)> {
        loop {
            let p = self.next_raw()?;
            if p.0 == proto::op::PING {
                self.send_packet(proto::op::PONG, &[]);
                continue;
            }
            return Some(p);
        }
    }

    fn next_raw(&mut self) -> Option<(u16, Vec<u8>)> {
        let len = {
            let rx = self.rx.borrow();
            if rx.len() < 4 {
                return None;
            }
            net::decode_len(&rx[..4])
        };
        if len == 0 || len > 0x10000 {
            *self.stage.borrow_mut() = Stage::Failed;
            return None;
        }
        if self.rx.borrow().len() < 4 + len {
            return None;
        }
        let mut body: Vec<u8> = self.rx.borrow()[4..4 + len].to_vec();
        self.rx.borrow_mut().drain(..4 + len);
        if let Some(c) = self.recv.as_mut() {
            c.decrypt(&mut body);
        }
        if body.len() < 2 {
            return None;
        }
        let op = u16::from_le_bytes([body[0], body[1]]);
        Some((op, body[2..].to_vec()))
    }

    /// Consume the 16-byte handshake if it has arrived, arming both ciphers.
    fn take_handshake(&mut self) -> Option<u16> {
        if self.rx.borrow().len() < 16 {
            return None;
        }
        let head: Vec<u8> = self.rx.borrow()[..16].to_vec();
        let hs = net::parse_handshake(&head)?;
        self.rx.borrow_mut().drain(..hs.consumed);
        self.version = hs.version;
        self.send = Some(net::Cipher::new(hs.iv_c2s));
        self.recv = Some(net::Cipher::new(hs.iv_s2c));
        Some(hs.version)
    }

    fn fail(&mut self, msg: &str) -> Option<String> {
        *self.stage.borrow_mut() = Stage::Failed;
        Some(msg.to_string())
    }

    /// Ask for the character list of a world/channel and move to the character screen.
    fn request_chars(&mut self, world: u8, channel: u8) {
        self.world = world;
        self.channel = channel;
        self.chars.clear();
        self.send_packet(proto::op::CHARLIST_REQ, &proto::req_charlist(world, channel));
        *self.stage.borrow_mut() = Stage::AwaitChars;
    }

    /// Tell the server where we are.
    ///
    /// Only when something changed, and at most a few times a second: the server re-broadcasts
    /// every one of these to everyone else in the map, so a per-frame stream would be 60x the
    /// traffic for no extra fidelity.
    fn report_position(&mut self, p: client::NetPos, dt: f64) {
        self.since_move += dt;
        let changed = self.last_pos != Some(p);
        if !changed || self.since_move < 0.1 {
            return;
        }
        let ms = (self.since_move * 1000.0).round().clamp(1.0, 5000.0) as u16;
        self.send_packet(
            proto::op::MOVE_PLAYER,
            &proto::req_move_player(p.x, p.y, p.vx, p.vy, p.fh, p.stance, ms),
        );
        self.last_pos = Some(p);
        self.since_move = 0.0;
    }

    /// Swing at everything in reach. The server recomputes the damage cap itself, so the
    /// number here is a claim it clamps, not a number it trusts.
    fn attack(&mut self, targets: &[(i32, i16, i16)], stance: u8) {
        if targets.is_empty() {
            return;
        }
        let t: Vec<proto::AttackTarget> = targets
            .iter()
            .map(|(oid, x, y)| proto::AttackTarget { oid: *oid, x: *x, y: *y, damage: 1 })
            .collect();
        self.send_packet(proto::op::CLOSE_RANGE_ATTACK, &proto::req_close_range_attack(&t, stance, 6, 120));
    }

    fn pickup(&mut self, oid: i32, x: i16, y: i16) {
        self.send_packet(proto::op::ITEM_PICKUP, &proto::req_pickup(x, y, oid));
    }

    /// Tell the server the map has finished loading.
    ///
    /// Timing matters: this must go out AFTER the monster spawns have arrived, because the
    /// server's handler walks the monsters that exist at that moment and assigns each one a
    /// controller. Sent too early - on SET_FIELD - it runs against an empty map and nothing
    /// ends up controlled, which is exactly why MOVE_LIFE was being ignored.
    fn map_loaded(&mut self) {
        self.send_packet(proto::op::PLAYER_MAP_TRANSFER, &[]);
    }

    /// Report the monsters we moved. The server answers each with MOVE_MONSTER_RESPONSE and
    /// relays the movement to everyone else in the map.
    fn report_mob_moves(&mut self, moves: &[client::MobMove]) {
        for m in moves {
            self.send_packet(
                proto::op::MOVE_LIFE,
                &proto::req_move_life(m.oid, m.move_id, m.from, m.to, m.vx, m.fh, m.stance, 300),
            );
        }
    }

    fn select_char(&mut self, id: i32) {
        self.char_id = id;
        self.send_packet(proto::op::CHAR_SELECT, &proto::req_char_select(id));
        *self.stage.borrow_mut() = Stage::AwaitMigrate;
    }

    /// Drive the exchange. Returns a status line whenever something worth showing happens.
    fn poll(&mut self) -> Option<String> {
        match self.stage() {
            Stage::Handshake => {
                let v = self.take_handshake()?;
                let payload = proto::req_login(&self.user.clone(), &self.pass.clone());
                if !self.send_packet(proto::op::LOGIN_PASSWORD, &payload) {
                    return self.fail("send failed");
                }
                *self.stage.borrow_mut() = Stage::AwaitLogin;
                Some(format!("v{v} handshake ok, signing in..."))
            }
            Stage::AwaitLogin => {
                while let Some((op, body)) = self.next_packet() {
                    if op != proto::op::LOGIN_STATUS {
                        continue; // ping / informational
                    }
                    let status = proto::Reader::new(&body).u8();
                    if status != 0 {
                        return self.fail(&format!("login rejected (status {status})"));
                    }
                    self.worlds.clear();
                    self.send_packet(proto::op::SERVERLIST_REQ, &[]);
                    *self.stage.borrow_mut() = Stage::Worlds;
                    return Some(format!("Welcome, {}!", self.user));
                }
                None
            }
            // The world list streams in as one packet per world, ending with a 0xFF marker.
            Stage::Worlds => {
                let mut got = false;
                while let Some((op, body)) = self.next_packet() {
                    if op != proto::op::SERVERLIST {
                        continue;
                    }
                    match proto::parse_world(&body) {
                        Some(w) => {
                            self.worlds.push(w);
                            got = true;
                        }
                        None => break, // end of list
                    }
                }
                got.then(|| format!("{} world(s)", self.worlds.len()))
            }
            Stage::AwaitChars => {
                while let Some((op, body)) = self.next_packet() {
                    if op != proto::op::CHARLIST {
                        continue;
                    }
                    let list = proto::parse_charlist(&body);
                    self.chars = list.chars;
                    *self.stage.borrow_mut() = Stage::Chars;
                    return Some(format!("{} character(s)", self.chars.len()));
                }
                None
            }
            Stage::AwaitMigrate => {
                while let Some((op, body)) = self.next_packet() {
                    if op != proto::op::SERVER_IP {
                        continue;
                    }
                    let Some(m) = proto::parse_migration(&body) else {
                        return self.fail("malformed migration packet");
                    };
                    // Reconnect through the proxy to the channel port. The server's own IP is
                    // its loopback address, so only the port travels with us.
                    if let Err(e) = self.open(m.port) {
                        return self.fail(&format!("channel proxy unreachable: {e}"));
                    }
                    *self.stage.borrow_mut() = Stage::ChanHandshake;
                    return Some(format!("entering channel on port {}...", m.port));
                }
                None
            }
            Stage::ChanHandshake => {
                let v = self.take_handshake()?;
                let id = self.char_id;
                self.send_packet(proto::op::PLAYER_LOGGEDIN, &id.to_le_bytes());
                *self.stage.borrow_mut() = Stage::AwaitField;
                Some(format!("channel v{v}, spawning..."))
            }
            Stage::AwaitField => {
                while let Some((op, body)) = self.next_packet() {
                    if op == proto::op::SET_FIELD {
                        // The full sheet needs the cash-equip set; the light parse never fails,
                        // so fall back to it rather than losing the spawn entirely.
                        if let Some(sheet) = proto::parse_char_sheet(&body) {
                            self.meso = sheet.meso;
                            self.items = sheet.items;
                            self.skills = sheet.skills;
                        }
                        let sf = proto::parse_set_field(&body);
                        if let Some(sf) = &sf {
                            self.sheet = Sheet {
                                level: sf.chr.level as i32,
                                hp: sf.chr.hp as i32,
                                max_hp: sf.chr.max_hp as i32,
                                mp: sf.chr.mp as i32,
                                max_mp: sf.chr.max_mp as i32,
                                exp: sf.chr.exp,
                                meso: 0,
                            };
                        }
                        self.spawn = sf;
                        *self.stage.borrow_mut() = Stage::InGame;
                        let map = self.spawn.as_ref().map(|s| s.chr.map_id).unwrap_or(0);
                        return Some(format!("in game, map {map}"));
                    }
                }
                None
            }
            // Keep draining once in game: nothing else reads the socket, and the drain is what
            // answers the server's keepalive. Map state is collected here for the game loop.
            Stage::InGame => {
                while let Some((o, body)) = self.next_packet() {
                    match o {
                        proto::op::SPAWN_MONSTER | proto::op::SPAWN_MONSTER_CONTROL => {
                            let ctl = o == proto::op::SPAWN_MONSTER_CONTROL;
                            // A 5-byte control packet is "stop controlling", not a spawn.
                            if ctl && body.len() <= 5 {
                                if let Some(m) = proto::parse_mob_spawn(&body, false) {
                                    self.events.push(MapEvent::MobRelease(m.oid));
                                }
                            } else if let Some(mut m) = proto::parse_mob_spawn(&body, ctl) {
                                m.controlled = ctl;
                                self.events.push(MapEvent::MobSpawn(m));
                            }
                        }
                        proto::op::KILL_MONSTER => {
                            if let Some((oid, _)) = proto::parse_kill_monster(&body) {
                                self.events.push(MapEvent::MobKill(oid));
                            }
                        }
                        proto::op::SHOW_MONSTER_HP => {
                            if let Some((oid, pct)) = proto::parse_monster_hp(&body) {
                                self.events.push(MapEvent::MobHp(oid, pct));
                            }
                        }
                        proto::op::DROP_ITEM => {
                            if let Some(d) = proto::parse_drop(&body) {
                                self.events.push(MapEvent::Drop(d));
                            }
                        }
                        proto::op::REMOVE_ITEM => {
                            if let Some(oid) = proto::parse_remove_item(&body) {
                                self.events.push(MapEvent::DropGone(oid));
                            }
                        }
                        proto::op::SHOW_STATUS_INFO => {
                            if let Some(gain) = proto::parse_exp_gain(&body) {
                                self.exp_gained += gain as i64;
                                self.events.push(MapEvent::Exp(gain));
                            }
                        }
                        proto::op::SPAWN_PLAYER => {
                            if let Some(pl) = proto::parse_player_spawn(&body) {
                                self.events.push(MapEvent::PlayerSpawn(pl));
                            }
                        }
                        proto::op::MOVE_PLAYER_BROADCAST => {
                            if let Some((id, Some((x, y)), _)) = proto::parse_player_move(&body) {
                                self.events.push(MapEvent::PlayerMove(id, x, y));
                            }
                        }
                        proto::op::REMOVE_PLAYER => {
                            if let Some(id) = proto::parse_player_remove(&body) {
                                self.events.push(MapEvent::PlayerLeave(id));
                            }
                        }
                        proto::op::STAT_CHANGED => {
                            use proto::stat;
                            let changes = proto::parse_stat_change(&body, false);
                            let before = self.sheet.level;
                            for c in &changes {
                                match c.stat {
                                    stat::LEVEL => self.sheet.level = c.value,
                                    stat::HP => self.sheet.hp = c.value,
                                    stat::MAXHP => self.sheet.max_hp = c.value,
                                    stat::MP => self.sheet.mp = c.value,
                                    stat::MAXMP => self.sheet.max_mp = c.value,
                                    stat::EXP => self.sheet.exp = c.value,
                                    stat::MESO => {
                                        self.sheet.meso = c.value;
                                        self.meso = c.value;
                                    }
                                    _ => {}
                                }
                            }
                            if self.sheet.level > before && before > 0 {
                                self.events.push(MapEvent::LevelUp(self.sheet.level));
                            }
                        }
                        proto::op::UPDATE_SKILLS => {
                            for sk in proto::parse_update_skills(&body) {
                                match self.skills.iter_mut().find(|s| s.id == sk.id) {
                                    Some(old) => *old = sk,
                                    None => self.skills.push(sk),
                                }
                            }
                        }
                        _ => {}
                    }
                }
                None
            }
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Character art, fetched from assetd
// ---------------------------------------------------------------------------

/// A single in-flight GET. `done` holds the body once it lands; `failed` marks a dead request
/// so the loop stops waiting on it.
struct Fetch {
    done: Rc<RefCell<Option<Vec<u8>>>>,
    failed: Rc<RefCell<bool>>,
}

/// Fire an async GET. Kept callback-based to match the WebSocket handling above, which avoids
/// pulling an async runtime into the shell for what is a handful of requests.
fn fetch(url: &str) -> Fetch {
    let done: Rc<RefCell<Option<Vec<u8>>>> = Rc::new(RefCell::new(None));
    let failed = Rc::new(RefCell::new(false));
    let xhr = match XmlHttpRequest::new() {
        Ok(x) => x,
        Err(_) => {
            *failed.borrow_mut() = true;
            return Fetch { done, failed };
        }
    };
    if xhr.open_with_async("GET", url, true).is_err() {
        *failed.borrow_mut() = true;
        return Fetch { done, failed };
    }
    xhr.set_response_type(web_sys::XmlHttpRequestResponseType::Arraybuffer);
    let (d, f, x) = (done.clone(), failed.clone(), xhr.clone());
    let onload = Closure::wrap(Box::new(move |_e: web_sys::Event| {
        if x.status().unwrap_or(0) != 200 {
            *f.borrow_mut() = true;
            return;
        }
        match x.response() {
            Ok(v) => match v.dyn_into::<js_sys::ArrayBuffer>() {
                Ok(buf) => *d.borrow_mut() = Some(js_sys::Uint8Array::new(&buf).to_vec()),
                Err(_) => *f.borrow_mut() = true,
            },
            Err(_) => *f.borrow_mut() = true,
        }
    }) as Box<dyn FnMut(web_sys::Event)>);
    xhr.set_onload(Some(onload.as_ref().unchecked_ref()));
    onload.forget();

    let f2 = failed.clone();
    let onerr = Closure::wrap(Box::new(move |_e: web_sys::Event| {
        *f2.borrow_mut() = true;
    }) as Box<dyn FnMut(web_sys::Event)>);
    xhr.set_onerror(Some(onerr.as_ref().unchecked_ref()));
    onerr.forget();

    let _ = xhr.send();
    Fetch { done, failed }
}

/// Loads one character's `stand` animation: first the manifest, then each frame it names.
struct LookLoad {
    spec: String,
    index: Option<Fetch>,
    manifest: String,
    frames: Vec<(String, Fetch)>,
    ready: bool,
}

impl LookLoad {
    fn new(base: &str, spec: &str) -> LookLoad {
        LookLoad {
            spec: spec.to_string(),
            index: Some(fetch(&format!("{base}/char/{spec}/index.txt"))),
            manifest: String::new(),
            frames: Vec::new(),
            ready: false,
        }
    }

    /// Returns the decoded manifest + images once everything has arrived. Both the character
    /// screen (which wants the `stand` stance) and the game loop (which wants all of them)
    /// build from the same fetch.
    fn poll(&mut self, base: &str) -> Option<(String, Vec<(String, i32, i32, Vec<u8>)>)> {
        if self.ready {
            return None;
        }
        if let Some(f) = &self.index {
            if *f.failed.borrow() {
                self.ready = true;
                return None;
            }
            let body = f.done.borrow().clone();
            let Some(body) = body else { return None };
            self.manifest = String::from_utf8_lossy(&body).to_string();
            for l in self.manifest.lines() {
                let c: Vec<&str> = l.split_whitespace().collect();
                if c.len() >= 6 {
                    let url = format!("{base}/char/{}/{}", self.spec, c[3]);
                    self.frames.push((c[3].to_string(), fetch(&url)));
                }
            }
            self.index = None;
            if self.frames.is_empty() {
                self.ready = true;
                return None;
            }
        }
        if self.frames.iter().any(|(_, f)| *f.failed.borrow()) {
            self.ready = true;
            return None;
        }
        if !self.frames.iter().all(|(_, f)| f.done.borrow().is_some()) {
            return None;
        }
        let mut imgs = Vec::new();
        for (name, f) in &self.frames {
            let bytes = f.done.borrow().clone().unwrap_or_default();
            let (w, h, rgba) = decode_png(&bytes);
            imgs.push((name.clone(), w, h, rgba));
        }
        self.ready = true;
        Some((self.manifest.clone(), imgs))
    }
}

/// Fetches one baked map: transparent foreground, footholds, and every parallax layer.
/// Maps are static, so they are baked by `wzmap` and served as plain files.
struct MapLoad {
    base: String,
    id: i32,
    fg: Fetch,
    fh: Fetch,
    bgtxt: Fetch,
    manifest: String,
    layers: Vec<(String, Fetch)>,
    started_layers: bool,
    ready: bool,
}

impl MapLoad {
    fn new(base: &str, id: i32) -> MapLoad {
        let dir = format!("{base}/maps/{id}");
        MapLoad {
            base: base.to_string(),
            id,
            fg: fetch(&format!("{dir}/fg.png")),
            fh: fetch(&format!("{dir}/map.fh")),
            bgtxt: fetch(&format!("{dir}/bg.txt")),
            manifest: String::new(),
            layers: Vec::new(),
            started_layers: false,
            ready: false,
        }
    }

    fn failed(&self) -> bool {
        *self.fg.failed.borrow() || *self.fh.failed.borrow() || *self.bgtxt.failed.borrow()
    }

    /// (foreground png, foothold text, bg manifest, decoded bg layers) once everything lands.
    #[allow(clippy::type_complexity)]
    fn poll(&mut self) -> Option<(Vec<u8>, String, String, Vec<(String, i32, i32, Vec<u8>)>)> {
        if self.ready || self.failed() {
            return None;
        }
        if !self.started_layers {
            let body = self.bgtxt.done.borrow().clone();
            let Some(body) = body else { return None };
            self.manifest = String::from_utf8_lossy(&body).to_string();
            // First line is the map origin header; the rest name one layer each.
            for l in self.manifest.lines().skip(1) {
                if let Some(name) = l.split_whitespace().next() {
                    let url = format!("{}/maps/{}/{}", self.base, self.id, name);
                    self.layers.push((name.to_string(), fetch(&url)));
                }
            }
            self.started_layers = true;
        }
        if self.layers.iter().any(|(_, f)| *f.failed.borrow()) {
            self.ready = true;
            return None;
        }
        let fg = self.fg.done.borrow().clone()?;
        let fh = self.fh.done.borrow().clone()?;
        if !self.layers.iter().all(|(_, f)| f.done.borrow().is_some()) {
            return None;
        }
        let mut imgs = Vec::new();
        for (name, f) in &self.layers {
            let bytes = f.done.borrow().clone().unwrap_or_default();
            let (w, h, rgba) = decode_png(&bytes);
            imgs.push((name.clone(), w, h, rgba));
        }
        self.ready = true;
        Some((fg, String::from_utf8_lossy(&fh).to_string(), self.manifest.clone(), imgs))
    }
}

/// Fetches one monster's sprite set from assetd. Same manifest shape as a character look, so
/// the same two-step fetch works for both.
struct MobLoad {
    id: i32,
    index: Option<Fetch>,
    manifest: String,
    frames: Vec<(String, Fetch)>,
    ready: bool,
}

impl MobLoad {
    fn new(base: &str, id: i32) -> MobLoad {
        MobLoad {
            id,
            index: Some(fetch(&format!("{base}/mob/{id}/index.txt"))),
            manifest: String::new(),
            frames: Vec::new(),
            ready: false,
        }
    }

    fn done(&self) -> bool {
        self.ready
    }

    fn poll(&mut self, base: &str) -> Option<HashMap<String, Vec<client::Frame>>> {
        if self.ready {
            return None;
        }
        if let Some(f) = &self.index {
            if *f.failed.borrow() {
                self.ready = true;
                return None;
            }
            let body = f.done.borrow().clone();
            let Some(body) = body else { return None };
            self.manifest = String::from_utf8_lossy(&body).to_string();
            for l in self.manifest.lines() {
                let c: Vec<&str> = l.split_whitespace().collect();
                if c.len() >= 6 {
                    self.frames.push((c[3].to_string(), fetch(&format!("{base}/mob/{}/{}", self.id, c[3]))));
                }
            }
            self.index = None;
            if self.frames.is_empty() {
                self.ready = true;
                return None;
            }
        }
        if self.frames.iter().any(|(_, f)| *f.failed.borrow()) {
            self.ready = true;
            return None;
        }
        if !self.frames.iter().all(|(_, f)| f.done.borrow().is_some()) {
            return None;
        }
        let mut imgs = Vec::new();
        for (name, f) in &self.frames {
            let bytes = f.done.borrow().clone().unwrap_or_default();
            let (w, h, rgba) = decode_png(&bytes);
            imgs.push((name.clone(), w, h, rgba));
        }
        self.ready = true;
        Some(client::parse_char(&self.manifest, &imgs))
    }
}

/// The look spec assetd expects: `skin-face-hair-equip.equip.equip`.
fn look_spec(look: &proto::Look) -> String {
    let equips: Vec<String> = look.equips.iter().map(|(_, id)| id.to_string()).collect();
    format!("{}-{}-{}-{}", look.skin, look.face, look.hair, equips.join("."))
}

fn raf(window: &web_sys::Window, f: &Closure<dyn FnMut(f64)>) {
    window
        .request_animation_frame(f.as_ref().unchecked_ref())
        .expect("requestAnimationFrame");
}

/// Which front-end screen is showing.
enum Screen {
    Login,
    World(WorldSelect),
    Char(CharSelect, Vec<LookLoad>),
    /// Waiting for the real map (and the player's own sprite set) to arrive.
    Loading(MapLoad, Option<LookLoad>, String),
    Game,
}

#[wasm_bindgen(start)]
pub fn start() -> Result<(), JsValue> {
    console_error_panic_hook::set_once();

    let game = Rc::new(RefCell::new(Game::new(
        FG,
        FH,
        BGTXT,
        &decode_all(BG_FILES),
        CHARTXT,
        &decode_all(CHAR_FILES),
    )));
    let ui = Rc::new(UiAssets::new(UITXT, &decode_all(UI_FILES)));
    let login = Rc::new(RefCell::new(LoginScreen::new()));
    // Camera and scroll animations between the three front-end scenes.
    let front = Rc::new(RefCell::new(FrontEnd::new()));

    let window = web_sys::window().unwrap();
    let document = window.document().unwrap();
    let canvas = document
        .get_element_by_id("screen")
        .unwrap()
        .dyn_into::<HtmlCanvasElement>()?;
    canvas.set_width(VW as u32);
    canvas.set_height(VH as u32);
    let ctx = canvas
        .get_context("2d")?
        .unwrap()
        .dyn_into::<CanvasRenderingContext2d>()?;

    // wsproxy and assetd both run beside the page.
    let (proxy, asset_base) = {
        let loc = window.location();
        let host = loc.hostname().unwrap_or_else(|_| "127.0.0.1".into());
        (format!("ws://{host}:8081"), String::new())
    };
    let _ = &asset_base; // assets are same-origin, so relative URLs are correct
    let net_state = Rc::new(RefCell::new(Net::new(proxy)));
    let screen = Rc::new(RefCell::new(Screen::Login));
    // The character's own sprite set may finish downloading before the map does.
    #[allow(clippy::type_complexity)]
    let pending_char: Rc<RefCell<Option<(String, Vec<(String, i32, i32, Vec<u8>)>)>>> =
        Rc::new(RefCell::new(None));
    // In-flight monster sprite downloads, keyed by monster type.
    let mob_art: Rc<RefCell<HashMap<i32, MobLoad>>> = Rc::new(RefCell::new(HashMap::new()));
    // Other characters: their look spec, and the fetch of their sprite set.
    let peer_specs: Rc<RefCell<HashMap<i32, String>>> = Rc::new(RefCell::new(HashMap::new()));
    let peer_art: Rc<RefCell<HashMap<i32, LookLoad>>> = Rc::new(RefCell::new(HashMap::new()));

    let input = Rc::new(RefCell::new(Input::default()));
    install_input(&window, &document, &canvas, &input)?;

    // ---- frame loop ----
    let mut rgba = vec![0u8; VW * VH * 4];
    let mut fb = vec![0u32; VW * VH];
    let last = Rc::new(RefCell::new(0.0f64));
    let f = Rc::new(RefCell::new(None::<Closure<dyn FnMut(f64)>>));
    let g = f.clone();
    let win2 = window.clone();
    *g.borrow_mut() = Some(Closure::wrap(Box::new(move |ts: f64| {
        let dt = {
            let mut l = last.borrow_mut();
            let d = if *l == 0.0 { 1.0 / 60.0 } else { (ts - *l) / 1000.0 };
            *l = ts;
            d
        };

        // ---- shared input snapshot ----
        let (mx, my, clicked, down, enter, tab, del, typed, backspaces, attack_key) = {
            let mut i = input.borrow_mut();
            let c = i.click;
            i.click = false;
            let e = i.enter;
            i.enter = false;
            let t = i.tab;
            i.tab = false;
            let d = i.del;
            i.del = false;
            let ty: Vec<char> = i.typed.drain(..).collect();
            let bs = i.backspace;
            i.backspace = 0;
            let atk = i.attack;
            i.attack = false;
            (i.mx, i.my, c, i.mouse_down, e, t, d, ty, bs, atk)
        };

        front.borrow_mut().update(dt, &ui);

        // ---- drive the connection, then react to where it got to ----
        let status = net_state.borrow_mut().poll();
        if let Some(msg) = &status {
            let mut lg = login.borrow_mut();
            lg.status = msg.clone();
            lg.busy = false;
        }
        let stage = net_state.borrow().stage();

        // Advance the screen when the connection reaches a new milestone.
        let want_world = matches!(stage, Stage::Worlds) && matches!(*screen.borrow(), Screen::Login);
        if want_world {
            let rows: Vec<WorldRow> = net_state
                .borrow()
                .worlds
                .iter()
                .map(|w| WorldRow { id: w.id, name: w.name.clone(), channels: w.channels.len() })
                .collect();
            if !rows.is_empty() {
                // Pan up to the world scene. The parchment stays rolled: the player picks a
                // world first, and only then does the channel list unroll.
                front.borrow_mut().go(VIEW_WORLD, None, None);
                *screen.borrow_mut() = Screen::World(WorldSelect::new(rows));
            }
        }
        let want_chars = matches!(stage, Stage::Chars) && matches!(*screen.borrow(), Screen::World(_));
        if want_chars {
            let n = net_state.borrow();
            let rows: Vec<CharRow> = n
                .chars
                .iter()
                .map(|c| CharRow {
                    id: c.id,
                    name: c.name.clone(),
                    level: c.level,
                    job: c.job,
                    str_: c.str_,
                    dex: c.dex,
                    int_: c.int_,
                    luk: c.luk,
                    frames: Vec::new(),
                })
                .collect();
            let loads: Vec<LookLoad> =
                n.chars.iter().map(|c| LookLoad::new("", &look_spec(&c.look))).collect();
            drop(n);
            // Roll the world parchment back up, pan on, then unfurl the character one.
            front
                .borrow_mut()
                .go(VIEW_CHAR, Some("scroll_wsclose"), Some("scroll_csopen"));
            *screen.borrow_mut() = Screen::Char(CharSelect::new(rows), loads);
        }
        // The server decides which map we are in, so the map is fetched only once SET_FIELD
        // has told us. Until then the loading screen holds.
        let entering = matches!(stage, Stage::InGame)
            && matches!(*screen.borrow(), Screen::Char(_, _) | Screen::World(_));
        if entering {
            let n = net_state.borrow();
            let map_id = n.spawn.as_ref().map(|s| s.chr.map_id).unwrap_or(0);
            let spec = n
                .chars
                .iter()
                .find(|c| c.id == n.char_id)
                .map(|c| look_spec(&c.look));
            drop(n);
            let look = spec.as_ref().map(|s| LookLoad::new("", s));
            *screen.borrow_mut() =
                Screen::Loading(MapLoad::new("", map_id), look, format!("loading map {map_id}..."));
        }

        // ---- per-screen update + render ----
        // Screen changes decided inside the match are applied after it, because `screen` is
        // mutably borrowed for its duration.
        let mut next_screen: Option<Screen> = None;
        let mut sc = screen.borrow_mut();
        match &mut *sc {
            Screen::Login => {
                {
                    let mut lg = login.borrow_mut();
                    lg.time += dt * 1000.0;
                    for c in typed {
                        lg.type_char(c);
                    }
                    for _ in 0..backspaces {
                        lg.backspace();
                    }
                    if tab {
                        lg.toggle_focus();
                    }
                    if del {
                        lg.clear_field();
                    }
                }
                let mut submit = enter;
                if clicked && matches!(login.borrow_mut().click(&ui, mx, my), LoginAction::Submit) {
                    submit = true;
                }
                if submit && stage != Stage::AwaitLogin && stage != Stage::Handshake {
                    let (u, p) = {
                        let lg = login.borrow();
                        (lg.user.clone(), lg.pass.clone())
                    };
                    if u.is_empty() {
                        login.borrow_mut().status = "Type an account name first".into();
                    } else {
                        {
                            let mut lg = login.borrow_mut();
                            lg.busy = true;
                            lg.status = "connecting...".into();
                        }
                        if let Err(e) = net_state.borrow_mut().start_login(&u, &p) {
                            let mut lg = login.borrow_mut();
                            lg.busy = false;
                            lg.status = format!("proxy unreachable: {e}");
                        }
                    }
                }
                login.borrow().render(&mut fb, &ui, &front.borrow(), mx, my, down);
            }
            Screen::World(ws) => {
                ws.time += dt * 1000.0;
                if clicked && !front.borrow().busy() {
                    match ws.click(&ui, mx, my) {
                        // Picking a world unrolls the channel scroll where we stand.
                        WorldAction::PickedWorld => {
                            front.borrow_mut().play("scroll_wsopen", false)
                        }
                        WorldAction::BackToWorlds => {
                            front.borrow_mut().play("scroll_wsclose", true)
                        }
                        WorldAction::Enter(w, ch) => net_state.borrow_mut().request_chars(w, ch),
                        WorldAction::Back | WorldAction::None => {}
                    }
                }
                ws.render(&mut fb, &ui, &front.borrow(), mx, my, down);
            }
            Screen::Char(cs, loads) => {
                cs.time += dt * 1000.0;
                // Character art arrives asynchronously; drop each set in as it lands.
                for (i, l) in loads.iter_mut().enumerate() {
                    if let Some((man, imgs)) = l.poll("") {
                        if let Some(row) = cs.chars.get_mut(i) {
                            row.frames =
                                client::parse_char(&man, &imgs).remove("stand1").unwrap_or_default();
                        }
                    }
                }
                if clicked && !front.borrow().busy() {
                    match cs.click(&ui, mx, my) {
                        CharAction::Select(id) => net_state.borrow_mut().select_char(id),
                        CharAction::New | CharAction::Delete(_) | CharAction::Back => {}
                        CharAction::None => {}
                    }
                }
                cs.render(&mut fb, &ui, &front.borrow(), mx, my, down);
            }
            Screen::Loading(map, look, msg) => {
                // The player's own sprite set can finish first or last; take whichever lands.
                let mut char_assets: Option<(String, Vec<(String, i32, i32, Vec<u8>)>)> = None;
                if let Some(l) = look {
                    if let Some(a) = l.poll("") {
                        char_assets = Some(a);
                    }
                }
                if let Some(ca) = char_assets {
                    *pending_char.borrow_mut() = Some(ca);
                }
                if let Some((fg, fh, bgman, bgimgs)) = map.poll() {
                    let (cman, cimgs) = match pending_char.borrow_mut().take() {
                        Some((m, i)) => (m, i),
                        // Fall back to the baked-in sprite set rather than spawning invisible.
                        None => (CHARTXT.to_string(), decode_all(CHAR_FILES)),
                    };
                    *game.borrow_mut() = Game::new(&fg, &fh, &bgman, &bgimgs, &cman, &cimgs);
                    // Now that the map really is loaded, claim the monsters on it.
                    net_state.borrow_mut().map_loaded();
                    // Deferred: `screen` is mutably borrowed for this whole match, so swapping
                    // it here would be a second borrow and panic - which froze the frame loop
                    // on the loading text the instant the map finished downloading.
                    next_screen = Some(Screen::Game);
                } else if map.failed() {
                    // No baked copy of this map yet - say so instead of hanging on a blank screen.
                    *msg = format!("map {} is not baked yet", map.id);
                }
                let m = msg.clone();
                fb.fill(0x0008090C);
                let w = client::ui::text_width(&m, 2);
                client::ui::text(&mut fb, (VW as i32 - w) / 2, VH as i32 / 2, &m, 0xE8DCC0, 2);
            }
            Screen::Game => {
                // Apply what the server said about monsters, then chase any art we lack.
                {
                    let mut gm = game.borrow_mut();
                    for ev in net_state.borrow_mut().events.drain(..) {
                        match ev {
                            MapEvent::MobSpawn(m) => {
                                gm.upsert_mob(m.oid, m.mob_id, m.x as f64, m.y as f64, m.fh);
                                if m.controlled {
                                    gm.set_mob_controlled(m.oid, true);
                                }
                            }
                            MapEvent::MobKill(oid) => gm.remove_mob(oid),
                            MapEvent::MobRelease(oid) => gm.set_mob_controlled(oid, false),
                            MapEvent::MobHp(oid, pct) => gm.set_mob_hp(oid, pct),
                            MapEvent::Drop(d) => {
                                gm.add_drop(d.oid, d.item_id, d.meso, d.x as f64, d.y as f64)
                            }
                            MapEvent::DropGone(oid) => gm.remove_drop(oid),
                            MapEvent::Exp(_) | MapEvent::LevelUp(_) => {}
                            MapEvent::PlayerSpawn(pl) => {
                                gm.upsert_player(pl.char_id, &pl.name, pl.x as f64, pl.y as f64);
                                peer_specs
                                    .borrow_mut()
                                    .insert(pl.char_id, look_spec(&pl.look));
                            }
                            MapEvent::PlayerMove(id, x, y) => {
                                // Only move someone already spawned; a stray broadcast should
                                // not conjure a character with no look.
                                if gm.has_player(id) {
                                    gm.move_player(id, x as f64, y as f64);
                                }
                            }
                            MapEvent::PlayerLeave(id) => {
                                gm.remove_player(id);
                                peer_specs.borrow_mut().remove(&id);
                                peer_art.borrow_mut().remove(&id);
                            }
                        }
                    }
                    let mut loads = mob_art.borrow_mut();
                    for id in gm.missing_mob_art() {
                        loads.entry(id).or_insert_with(|| MobLoad::new("", id));
                    }
                    loads.retain(|_, l| {
                        if let Some(frames) = l.poll("") {
                            gm.add_mob_sprites(l.id, frames);
                            return false;
                        }
                        // Drop finished-but-empty loads so a missing mob is not retried forever.
                        !l.done()
                    });
                    // Other characters, each fetched by their own look.
                    let specs = peer_specs.borrow();
                    let mut pl = peer_art.borrow_mut();
                    for id in gm.missing_peer_art() {
                        if let Some(spec) = specs.get(&id) {
                            pl.entry(id).or_insert_with(|| LookLoad::new("", spec));
                        }
                    }
                    let mut done_ids = Vec::new();
                    for (id, l) in pl.iter_mut() {
                        if let Some((man, imgs)) = l.poll("") {
                            gm.add_player_sprites(*id, client::parse_char(&man, &imgs));
                            done_ids.push(*id);
                        }
                    }
                    for id in done_ids {
                        pl.remove(&id);
                    }
                }
                let (dir, jump, down_key) = {
                    let mut i = input.borrow_mut();
                    let j = i.jump;
                    i.jump = false;
                    (i.dir(), j, i.down)
                };
                let mut gm = game.borrow_mut();
                gm.update(dt, dir, jump, down_key);
                let moves = gm.step_mob_ai(dt);
                if !moves.is_empty() {
                    net_state.borrow_mut().report_mob_moves(&moves);
                }
                // Attack, then sweep up anything within reach.
                if attack_key {
                    let stance = gm.net_pos().stance;
                    let targets = gm.mobs_in_reach(90.0);
                    net_state.borrow_mut().attack(&targets, stance);
                }
                for (oid, dx, dy) in gm.drops_in_reach(40.0) {
                    net_state.borrow_mut().pickup(oid, dx, dy);
                }
                net_state.borrow_mut().report_position(gm.net_pos(), dt);
                gm.render();
                fb.copy_from_slice(&gm.fb);
                // Status bar: what the server says about the character, drawn over the map.
                {
                    let n = net_state.borrow();
                    let s = n.sheet;
                    let line = format!(
                        "LV {}   HP {}/{}   MP {}/{}   EXP {}   MESO {}   ITEMS {}   SKILLS {}   MOBS {}   DROPS {}   PLAYERS {}",
                        s.level, s.hp, s.max_hp, s.mp, s.max_mp, s.exp, n.meso,
                        n.items.len(), n.skills.len(), gm.mob_count(), gm.drop_count(), gm.peer_count()
                    );
                    let w = client::ui::text_width(&line, 2) + 16;
                    client::ui::rect(&mut fb, 8, VH as i32 - 30, w, 22, 0x000000, 150);
                    client::ui::text(&mut fb, 16, VH as i32 - 24, &line, 0xE8DCC0, 2);
                    if n.exp_gained > 0 {
                        let g = format!("+{} exp this session", n.exp_gained);
                        client::ui::text(&mut fb, 16, VH as i32 - 48, &g, 0xFFD54A, 1);
                    }
                }
            }
        }
        drop(sc);
        if let Some(next) = next_screen {
            *screen.borrow_mut() = next;
        }

        for (i, &p) in fb.iter().enumerate() {
            rgba[i * 4] = (p >> 16) as u8;
            rgba[i * 4 + 1] = (p >> 8) as u8;
            rgba[i * 4 + 2] = p as u8;
            rgba[i * 4 + 3] = 255;
        }
        let img =
            ImageData::new_with_u8_clamped_array_and_sh(Clamped(rgba.as_slice()), VW as u32, VH as u32)
                .unwrap();
        ctx.put_image_data(&img, 0.0, 0.0).unwrap();
        raf(&win2, f.borrow().as_ref().unwrap());
    }) as Box<dyn FnMut(f64)>));
    raf(&window, g.borrow().as_ref().unwrap());
    Ok(())
}
