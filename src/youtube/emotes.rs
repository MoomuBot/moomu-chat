//! YouTube sends live chat text without an emoji catalog. Keep a small index of confirmed
//! global shortcuts, and leave unknown codes (including channel membership perks) as text.
//! https://developers.google.com/youtube/v3/live/docs/liveChatMessages

use super::{Notify, Platform, Shared, Ui};
use crate::backend::PickEmote;
use crate::emotes::Emote;
use crate::lines::{self, Part};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use tokio::task::JoinSet;

pub(super) type Map = HashMap<String, Emote>;

pub(super) static GLOBALS: LazyLock<Arc<Map>> = LazyLock::new(|| {
    Arc::new(
        CODES
            .iter()
            .map(|&(code, id)| {
                let e = Emote { src: format!("https://yt3.ggpht.com/{id}=s48-c"), srcset: String::new(), w: 24, h: 24, zw: false, by: "YouTube", global: true };
                (code.to_owned(), e)
            })
            .collect(),
    )
});

fn picker(map: &Map) -> Vec<PickEmote> {
    map.iter().filter(|(_, e)| !e.zw).map(|(code, e)| PickEmote { code: code.clone(), e: e.clone() }).collect()
}

/// The same verified shortcuts in a demo room, with no discovery requests.
pub fn global_emotes() -> Vec<PickEmote> {
    picker(&GLOBALS)
}

pub async fn picker_emotes(shared: &Shared, manual: bool) -> Vec<PickEmote> {
    if manual {
        let id = shared.channel_id.read().unwrap_or_else(|e| e.into_inner()).clone();
        refresh(shared, &id).await;
    }
    let map = shared.emotes.read().unwrap_or_else(|e| e.into_inner()).clone();
    picker(&map)
}

fn merge(mut external: Map) -> Map {
    // Keep the actual YouTube spelling and image if an extension also offers the same code.
    external.extend(GLOBALS.iter().map(|(code, e)| (code.clone(), e.clone())));
    external
}

async fn refresh(shared: &Shared, id: &str) -> bool {
    let external = crate::emotes::external(Platform::YouTube, id).await;
    if external.is_empty() {
        return false;
    }
    let map = Arc::new(merge(external));
    let current = shared.channel_id.read().unwrap_or_else(|e| e.into_inner());
    if *current != id {
        return false;
    }
    *shared.emotes.write().unwrap_or_else(|e| e.into_inner()) = map;
    true
}

/// Run only on the initial channel lookup or if a handle resolves to a different channel.
/// The room owns the task, so leaving cancels the lookup without touching the chat reader.
pub(super) fn set_channel(tasks: &mut JoinSet<()>, shared: &Arc<Shared>, notify: &Notify, route: &str, id: &str) {
    let mut current = shared.channel_id.write().unwrap_or_else(|e| e.into_inner());
    if *current == id {
        return;
    }
    *tasks = JoinSet::new();
    id.clone_into(&mut current);
    *shared.emotes.write().unwrap_or_else(|e| e.into_inner()) = GLOBALS.clone();
    drop(current);
    // Merged rooms do not get ChatReady from YouTube.
    notify(Ui::EmotesChanged { channel: route.to_owned(), platform: Platform::YouTube });

    let (shared, notify, route, id) = (shared.clone(), notify.clone(), route.to_owned(), id.to_owned());
    tasks.spawn(async move {
        if refresh(&shared, &id).await {
            notify(Ui::EmotesChanged { channel: route, platform: Platform::YouTube });
        }
    });
}

pub(super) fn parts(text: &str, map: &Map) -> Vec<Part> {
    // The shared tokenizer handles standalone codes, links, mentions and extension layers.
    // Native codes can also touch punctuation, text or each other, e.g. "hi:yt::yt:!".
    let parts = lines::parts(text, "", map, 0);
    if !parts.iter().any(|p| matches!(p, Part::Text { v } if v.contains(':'))) {
        return parts;
    }
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        let Part::Text { v } = part else {
            out.push(part);
            continue;
        };
        let mut start = 0;
        let mut open = None;
        for (end, _) in v.match_indices(':') {
            if let Some(i) = open {
                let code = &v[i..=end];
                if let Some(e) = GLOBALS.get(code) {
                    if i > start {
                        out.push(Part::Text { v: v[start..i].to_string() });
                    }
                    out.push(Part::Emote { code: code.to_string(), e: e.clone(), layers: Vec::new() });
                    start = end + 1;
                    open = None;
                    continue;
                }
            }
            open = Some(end);
        }
        if start == 0 {
            out.push(Part::Text { v });
        } else if start < v.len() {
            out.push(Part::Text { v: v[start..].to_string() });
        }
    }
    out
}

// Public YouTube shortcodes and CDN keys only. No page scraping, membership inference,
// or third-party runtime catalog. All 100 URLs checked as 48×48 PNGs against yt3.ggpht.com.
// https://gist.github.com/brainwo/8ea346ff73ace01aa5b7dd23014246e6
// https://gist.github.com/ZonianMidian/fc833761e7d31a3e64cd0ff288d61067
#[rustfmt::skip]
const CODES: &[(&str, &str)] = &[
    (":hand-pink-waving:", "KOxdr_z3A5h1Gb7kqnxqOCnbZrBmxI2B_tRQ453BhTWUhYAlpg5ZP8IKEBkcvRoY8grY91Q"),
    (":face-blue-smiling:", "cktIaPxFwnrPwn-alHvnvedHLUJwbHi8HCK3AgbHpphrMAW99qw0bDfxuZagSY5ieE9BBrA"),
    (":face-red-droopy-eyes:", "oih9s26MOYPWC_uL6tgaeOlXSGBv8MMoDrWzBt-80nEiVSL9nClgnuzUAKqkU9_TWygF6CI"),
    (":face-purple-crying:", "g6_km98AfdHbN43gvEuNdZ2I07MmzVpArLwEvNBwwPqpZYzszqhRzU_DXALl11TchX5_xFE"),
    (":text-green-game-over:", "cr36FHhSiMAJUSpO9XzjbOgxhtrdJNTVJUlMJeOOfLOFzKleAKT2SEkZwbqihBqfTXYCIg"),
    (":person-turqouise-waving:", "uNSzQ2M106OC1L3VGzrOsGNjopboOv-m1bnZKFGuh0DxcceSpYHhYbuyggcgnYyaF3o-AQ"),
    (":face-green-smiling:", "G061SAfXg2bmG1ZXbJsJzQJpN8qEf_W3f5cb5nwzBYIV58IpPf6H90lElDl85iti3HgoL3o"),
    (":face-orange-frowning:", "Ar8jaEIxzfiyYmB7ejDOHba2kUMdR37MHn_R39mtxqO5CD4aYGvjDFL22DW_Cka6LKzhGDk"),
    (":eyes-purple-crying:", "FrYgdeZPpvXs-6Mp305ZiimWJ0wV5bcVZctaUy80mnIdwe-P8HRGYAm0OyBtVx8EB9_Dxkc"),
    (":face-fuchsia-wide-eyes:", "zdcOC1SMmyXJOAddl9DYeEFN9YYcn5mHemJCdRFQMtDuS0V-IyE-5YjNUL1tduX1zs17tQ"),
    (":cat-orange-whistling:", "0ocqEmuhrKCK87_J21lBkvjW70wRGC32-Buwk6TP4352CgcNjL6ug8zcsel6JiPbE58xhq5g"),
    (":face-blue-wide-eyes:", "2Ht4KImoWDlCddiDQVuzSJwpEb59nZJ576ckfaMh57oqz2pUkkgVTXV8osqUOgFHZdUISJM"),
    (":face-orange-raised-eyebrow:", "JbCfmOgYI-mO17LPw8e_ycqbBGESL8AVP6i7ZsBOVLd3PEpgrfEuJ9rEGpP_unDcqgWSCg"),
    (":face-fuchsia-tongue-out:", "EURfJZi_heNulV3mfHzXBk8PIs9XmZ9lOOYi5za6wFMCGrps4i2BJX9j-H2gK6LIhW6h7sY"),
    (":face-orange-biting-nails:", "HmsXEgqUogkQOnL5LP_FdPit9Z909RJxby-uYcPxBLNhaPyqPTcGwvGaGPk2hzB_cC0hs_pV"),
    (":face-red-heart-shape:", "I0Mem9dU_IZ4a9cQPzR0pUJ8bH-882Eg0sDQjBmPcHA6Oq0uXOZcsjPvPbtormx91Ha2eRA"),
    (":face-fuchsia-poop-shape:", "_xlyzvSimqMzhdhODyqUBLXIGA6F_d5en2bq-AIfc6fc3M7tw2jucuXRIo5igcW3g9VVe3A"),
    (":face-purple-wide-eyes:", "5RDrtjmzRQKuVYE_FKPUHiGh7TNtX5eSNe6XzcSytMsHirXYKunxpyAsVacTFMg0jmUGhQ"),
    (":glasses-purple-yellow-diamond:", "EnDBiuksboKsLkxp_CqMWlTcZtlL77QBkbjz_rLedMSDzrHmy_6k44YWFy2rk4I0LG6K2KI"),
    (":face-pink-tears:", "RL5QHCNcO_Mc98SxFEblXZt9FNoh3bIgsjm0Kj8kmeQJWMeTu7JX_NpICJ6KKwKT0oVHhAA"),
    (":body-blue-raised-arms:", "2Jds3I9UKOfgjid97b_nlDU4X2t5MgjTof8yseCp7M-6ZhOhRkPGSPfYwmE9HjCibsfA1Uzo"),
    (":hand-orange-covering-eyes:", "y8ppa6GcJoRUdw7GwmjDmTAnSkeIkUptZMVQuFmFaTlF_CVIL7YP7hH7hd0TJbd8p9w67IM"),
    (":trophy-yellow-smiling:", "7tf3A_D48gBg9g2N0Rm6HWs2aqzshHU4CuVubTXVxh1BP7YDBRC6pLBoC-ibvr-zCl_Lgg"),
    (":eyes-pink-heart-shape:", "5vzlCQfQQdzsG7nlQzD8eNjtyLlnATwFwGvrMpC8dgLcosNhWLXu8NN9qIS3HZjJYd872dM"),
    (":face-turquoise-covering-eyes:", "H2HNPRO8f4SjMmPNh5fl10okSETW7dLTZtuE4jh9D6pSmaUiLfoZJ2oiY-qWU3Owfm1IsXg"),
    (":hand-green-crystal-ball:", "qZfJrWDEmR03FIak7PMNRNpMjNsCnOzD9PqK8mOpAp4Kacn_uXRNJNb99tE_1uyEbvgJReF2"),
    (":face-turquoise-drinking-coffee:", "myqoI1MgFUXQr5fuWTC9mz0BCfgf3F8GSDp06o1G7w6pTz48lwARjdG8vj0vMxADvbwA1dA"),
    (":body-green-covering-eyes:", "UR8ydcU3gz360bzDsprB6d1klFSQyVzgn-Fkgu13dIKPj3iS8OtG1bhBUXPdj9pMwtM00ro"),
    (":goat-turquoise-white-horns:", "jMnX4lu5GnjBRgiPtX5FwFmEyKTlWFrr5voz-Auko35oP0t3-zhPxR3PQMYa-7KhDeDtrv4"),
    (":hand-purple-blue-peace:", "-sC8wj6pThd7FNdslEoJlG4nB9SIbrJG3CRGh7-bNV0RVfcrJuwiWHoUZ6UmcVs7sQjxTg4"),
    (":face-blue-question-mark:", "Wx4PMqTwG3f4gtR7J9Go1s8uozzByGWLSXHzrh3166ixaYRinkH_F05lslfsRUsKRvHXrDk"),
    (":face-blue-covering-eyes:", "kj3IgbbR6u-mifDkBNWVcdOXC-ut-tiFbDpBMGVeW79c2c54n5vI-HNYCOC6XZ9Bzgupc10"),
    (":face-purple-smiling-fangs:", "k1vqi6xoHakGUfa0XuZYWHOv035807ARP-ZLwFmA-_NxENJMxsisb-kUgkSr96fj5baBOZE"),
    (":face-purple-sweating:", "tRnrCQtEKlTM9YLPo0vaxq9mDvlT0mhDld2KI7e_nDRbhta3ULKSoPVHZ1-bNlzQRANmH90"),
    (":face-purple-smiling-tears:", "MJV1k3J5s0hcUfuo78Y6MKi-apDY5NVDjO9Q7hL8fU4i0cIBgU-cU4rq4sHessJuvuGpDOjJ"),
    (":face-blue-star-eyes:", "m_ANavMhp6cQ1HzX0HCTgp_er_yO2UA28JPbi-0HElQgnQ4_q5RUhgwueTpH-st8L3MyTA"),
    (":face-blue-heart-eyes:", "M9tzKd64_r3hvgpTSgca7K3eBlGuyiqdzzhYPp7ullFAHMgeFoNLA0uQ1dGxj3fXgfcHW4w"),
    (":face-blue-three-eyes:", "nSQHitVplLe5uZC404dyAwv1f58S3PN-U_799fvFzq-6b3bv-MwENO-Zs1qQI4oEXCbOJg"),
    (":face-blue-droopy-eyes:", "hGPqMUCiXGt6zuX4dHy0HRZtQ-vZmOY8FM7NOHrJTta3UEJksBKjOcoE6ZUAW9sz7gIF_nk"),
    (":planet-orange-purple-ring:", "xkaLigm3P4_1g4X1JOtkymcC7snuJu_C5YwIFAyQlAXK093X0IUjaSTinMTLKeRZ6280jXg"),
    (":face-turquoise-speaker-shape:", "WTFFqm70DuMxSC6ezQ5Zs45GaWD85Xwrd9Sullxt54vErPUKb_o0NJQ4kna5m7rvjbRMgr3A"),
    (":octopus-red-waving:", "L9Wo5tLT_lRQX36iZO_fJqLJR4U74J77tJ6Dg-QmPmSC_zhVQ-NodMRc9T0ozwvRXRaT43o"),
    (":pillow-turquoise-hot-chocolate:", "cAR4cehRxbn6dPbxKIb-7ShDdWnMxbaBqy2CXzBW4aRL3IqXs3rxG0UdS7IU71OEU7LSd20q"),
    (":hourglass-purple-sand-orange:", "MFDLjasPt5cuSM_tK5Fnjaz_k08lKHdX_Mf7JkI6awaHriC3rGL7J_wHxyG6PPhJ8CJ6vsQ"),
    (":fish-orange-wide-eyes:", "iQLKgKs7qL3091VHgVgpaezc62uPewy50G_DoI0dMtVGmQEX5pflZrUxWfYGmRfzfUOOgJs"),
    (":popcorn-yellow-striped-smile:", "TW_GktV5uVYviPDtkCRCKRDrGlUc3sJ5OHO81uqdMaaHrIQ5-sXXwJfDI3FKPyv4xtGpOlg"),
    (":penguin-blue-waving-tear:", "p2u7dcfZau4_bMOMtN7Ma8mjHX_43jOjDwITf4U9adT44I-y-PT7ddwPKkfbW6Wx02BTpNoC"),
    (":clock-turquoise-looking-up:", "tDnDkDZykkJTrsWEJPlRF30rmbek2wcDcAIymruOvSLTsUFIZHoAiYTRe9OtO-80lDfFGvo"),
    (":face-red-smiling-live:", "14Pb--7rVcqnHvM7UlrYnV9Rm4J-uojX1B1kiXYvv1my-eyu77pIoPR5sH28-eNIFyLaQHs"),
    (":hands-yellow-heart-red:", "qWSu2zrgOKLKgt_E-XUP9e30aydT5aF3TnNjvfBL55cTu1clP8Eoh5exN3NDPEVPYmasmoA"),
    (":volcano-green-lava-orange:", "_IWOdMxapt6IBY5Cb6LFVkA3J77dGQ7P2fuvYYv1-ahigpVfBvkubOuGLSCyFJ7jvis-X8I"),
    (":person-turquoise-waving-speech:", "gafhCE49PH_9q-PuigZaDdU6zOKD6grfwEh1MM7fYVs7smAS_yhYCBipq8gEiW73E0apKTzi"),
    (":face-orange-tv-shape:", "EVK0ik6dL5mngojX9I9Juw4iFh053emP0wcUjZH0whC_LabPq-DZxN4Jg-tpMcEVfJ0QpcJ4"),
    (":face-blue-spam-shape:", "hpwvR5UgJtf0bGkUf8Rn-jTlD6DYZ8FPOFY7rhZZL-JHj_7OPDr7XUOesilRPxlf-aW42Zg"),
    (":face-fuchsia-flower-shape:", "o9kq4LQ0fE_x8yxj29ZeLFZiUFpHpL_k2OivHbjZbttzgQytU49Y8-VRhkOP18jgH1dQNSVz"),
    (":person-blue-holding-pencil:", "TKgph5IHIHL-A3fgkrGzmiNXzxJkibB4QWRcf_kcjIofhwcUK_pWGUFC4xPXoimmne3h8eQ"),
    (":body-turquoise-yoga-pose:", "GW3otW7CmWpuayb7Ddo0ux5c-OvmPZ2K3vaytJi8bHFjcn-ulT8vcHMNcqVqMp1j2lit2Vw"),
    (":location-yellow-teal-bars:", "YgeWJsRspSlAp3BIS5HMmwtpWtMi8DqLg9fH7DwUZaf5kG4yABfE1mObAvjCh0xKX_HoIR23"),
    (":person-turquoise-writing-headphones:", "DC4KrwzNkVxLZa2_KbKyjZTUyB9oIvH5JuEWAshsMv9Ctz4lEUVK0yX5PaMsTK3gGS-r9w"),
    (":person-turquoise-wizard-wand:", "OiZeNvmELg2PQKbT5UCS0xbmsGbqRBSbaRVSsKnRS9gvJPw7AzPp-3ysVffHFbSMqlWKeQ"),
    (":person-blue-eating-spaghetti:", "AXZ8POmCHoxXuBaRxX6-xlT5M-nJZmO1AeUNo0t4o7xxT2Da2oGy347sHpMM8shtUs7Xxh0"),
    (":face-turquoise-music-note:", "-K6oRITFKVU8V4FedrqXGkV_vTqUufVCQpBpyLK6w3chF4AS1kzT0JVfJxhtlfIAw5jrNco"),
    (":person-pink-swaying-hair:", "L8cwo8hEoVhB1k1TopQaeR7oPTn7Ypn5IOae5NACgQT0E9PNYkmuENzVqS7dk2bYRthNAkQ"),
    (":person-blue-speaking-microphone:", "FMaw3drKKGyc6dk3DvtHbkJ1Ki2uD0FLqSIiFDyuChc1lWcA9leahX3mCFMBIWviN2o8eyc"),
    (":rocket-red-countdown-liftoff:", "lQZFYAeWe5-SJ_fz6dCAFYz1MjBnEek8DvioGxhlj395UFTSSHqYAmfhJN2i0rz3fDD5DQ"),
    (":face-purple-rain-drops:", "woHW5Jl2RD0qxijnl_4vx4ZhP0Zp65D4Ve1DM_HrwJW-Kh6bQZoRjesGnEwjde8F4LynrQ"),
    (":face-pink-drinking-tea:", "WRLIgKpnClgYOZyAwnqP-Edrdxu6_N19qa8gsB9P_6snZJYIMu5YBJX8dlM81YG6H307KA"),
    (":person-purple-stage-event:", "YeVVscOyRcDJAhKo2bMwMz_B6127_7lojqafTZECTR9NSEunYO5zEi7R7RqxBD7LYLxfNnXe"),
    (":face-purple-open-box:", "7lJM2sLrozPtNLagPTcN0xlcStWpAuZEmO2f4Ej5kYgSp3woGdq3tWFrTH30S3mD2PyjlQ"),
    (":person-yellow-podium-blue:", "N28nFDm82F8kLPAa-jY_OySFsn3Ezs_2Bl5kdxC8Yxau5abkj_XZHYsS3uYKojs8qy8N-9w"),
    (":baseball-white-cap-out:", "8DaGaXfaBN0c-ZsZ-1WqPJ6H9TsJOlUUQQEoXvmdROphZE9vdRtN0867Gb2YZcm2x38E9Q"),
    (":whistle-red-blow:", "DBu1ZfPJTnX9S1RyKKdBY-X_CEmj7eF6Uzl71j5jVBz5y4k9JcKnoiFtImAbeu4u8M2X8tU"),
    (":person-turquoise-crowd-surf:", "Q0wFvHZ5h54xGSTo-JeGst6InRU3yR6NdBRoyowaqGY66LPzdcrV2t-wBN21kBIdb2TeNA"),
    (":finger-red-number-one:", "Hbk0wxBzPTBCDvD_y4qdcHL5_uu7SeOnaT2B7gl9GLB4u8Ecm9OaXCGSMMUBFeNGl5Q3fHJ2"),
    (":text-yellow-goal:", "tnHp8rHjXecGbGrWNcs7xss_aVReaYE6H-QWRCXYg_aaYszHXnbP_pVADnibUiimspLvgX0L"),
    (":medal-yellow-first-red:", "EEHiiIalCBKuWDPtNOjjvmEZ-KRkf5dlgmhe5rbLn8aZQl-pNz_paq5UjxNhCrI019TWOQ"),
    (":person-blue-wheelchair-race:", "ZepxPGk5TwzrKAP9LUkzmKmEkbaF5OttNyybwok6mJENw3p0lxDXkD1X2_rAwGcUM0L-D04"),
    (":card-red-penalty:", "uRDUMIeAHnNsaIaShtRkQ6hO0vycbNH_BQT7i3PWetFJb09q88RTjxwzToBy9Cez20D7hA"),
    (":stopwatch-blue-hand-timer:", "DCvefDAiskRfACgolTlvV1kMfiZVcG50UrmpnRrg3k0udFWG2Uo9zFMaJrJMSJYwcx6fMgk"),
    (":yt:", "IkpeJf1g9Lq0WNjvSa4XFq4LVNZ9IP5FKW8yywXb12djo1OGdJtziejNASITyq4L0itkMNw"),
    (":oops:", "PFoVIqIiFRS3aFf5-bt_tTC0WrDm_ylhF4BKKwgqAASNb7hVgx_adFP-XVhFiJLXdRK0EQ"),
    (":buffering:", "5gfMEfdqO9CiLwhN9Mq7VI6--T2QFp8AXNNy5Fo7btfY6fRKkThWq35SCZ6SPMVCjg-sUA"),
    (":stayhome:", "_1FGHypiub51kuTiNBX1a0H3NyFih3TnHX7bHU06j_ajTzT0OQfMLl9RI1SiQoxtgA2Grg"),
    (":dothefive:", "-nM0DOd49969h3GNcl705Ti1fIf1ZG_E3JxcOUVV-qPfCW6jY8xZ98caNLHkVSGRTSEb7Y9y"),
    (":elbowbump:", "2ou58X5XuhTrxjtIM2wew1f-HKRhN_T5SILQgHE-WD9dySzzJdGwL4R1gpKiJXcbtq6sjQ"),
    (":goodvibes:", "2CvFOwgKpL29mW_C51XvaWa7Eixtv-3tD1XvZa1_WemaDDL2AqevKbTZ1rdV0OWcnOZRag"),
    (":thanksdoc:", "bUnO_VwXW2hDf-Da8D64KKv6nBJDYUBuo13RrOg141g2da8pi9-KClJYlUDuqIwyPBfvOO8"),
    (":videocall:", "k5v_oxUzRWmTOXP0V6WJver6xdS1lyHMPcMTfxn23Md6rmixoR5RZUusFbZi1uZwjF__pv4"),
    (":virtualhug:", "U1TjOZlqtS58NGqQhE8VWDptPSrmJNkrbVRp_8jI4f84QqIGflq2Ibu7YmuOg5MmVYnpevc"),
    (":yougotthis:", "s3uOe4lUx3iPIt1h901SlMp_sKCTp3oOVj1JV8izBw_vDVLxFqk5dq-3NX-nK_gnUwVEXld3"),
    (":sanitizer:", "EJ_8vc4Gl-WxCWBurHwwWROAHrPzxgePodoNfkRY1U_I8L1O2zlqf7-wfUtTeyzq2qHNnocZ"),
    (":takeout:", "FizHI5IYMoNql9XeP7TV3E0ffOaNKTUSXbjtJe90e1OUODJfZbWU37VqBbTh-vpyFHlFIS0"),
    (":hydrate:", "tpgZgmhX8snKniye36mnrDVfTnlc44EK92EPeZ0m9M2EPizn1vKEGJzNYdp7KQy6iNZlYDc1"),
    (":chillwcat:", "y03dFcPc1B7CO20zgQYzhcRPka5Bhs6iSg57MaxJdhaLidFvvXBLf_i4_SHG7zJ_2VpBMNs"),
    (":chillwdog:", "Ir9mDxzUi0mbqyYdJ3N9Lq7bN5Xdt0Q7fEYFngN3GYAcJT_tccH1as1PKmInnpt2cbWOam4"),
    (":elbowcough:", "DTR9bZd1HOqpRJyz9TKiLb0cqe5Hb84Yi_79A6LWlN1tY-5kXqLDXRmtYVKE9rcqzEghmw"),
    (":learning:", "ZuBuz8GAQ6IEcQc7CoJL8IEBTYbXEvzhBeqy1AiytmhuAT0VHjpXEjd-A5GfR4zDin1L53Q"),
    (":washhands:", "qXUeUW0KpKBc9Z3AqUqr_0B7HbW1unAv4qmt7-LJGUK_gsFBIaHISWJNt4n3yvmAnQNZHE-u"),
    (":socialdist:", "igBNi55-TACUi1xQkqMAor-IEXmt8He56K7pDTG5XoTsbM-rVswNzUfC5iwnfrpunWihrg"),
    (":shelterin:", "gjC5x98J4BoVSEPfFJaoLtc4tSBGSEdIlfL2FV4iJG9uGNykDP9oJC_QxAuBTJy6dakPxVeC"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lines::ChatEvent;
    use crate::youtube::{item, item_with_emotes, Me};
    use serde_json::json;
    use std::collections::HashSet;

    #[test]
    fn picker_and_messages_use_the_same_verified_youtube_images() {
        let all = global_emotes();
        assert_eq!(all.len(), 100);
        let mut seen = HashSet::new();
        for pick in &all {
            assert!(seen.insert(&pick.e.src));
            assert!(pick.e.src.starts_with("https://yt3.ggpht.com/") && pick.e.src.ends_with("=s48-c"));
            assert_eq!(pick.e.by, "YouTube");
            assert!(pick.e.global && !pick.e.zw);
            let parts = parts(&pick.code, &GLOBALS);
            assert!(matches!(&parts[..], [Part::Emote{ code, e, .. }] if code == &pick.code && e == &pick.e));
        }
    }

    #[test]
    fn touching_codes_keep_unicode_punctuation_unknown_members_and_links() {
        let p = parts("🫶:yt::face-red-droopy-eyes:! :_MapleWave: https://moomu.live/:yt: @maple", &GLOBALS);
        assert!(matches!(&p[0], Part::Text{v} if v == "🫶"));
        assert!(matches!(&p[1], Part::Emote{code,..} if code == ":yt:"));
        assert!(matches!(&p[2], Part::Emote{code,..} if code == ":face-red-droopy-eyes:"));
        assert!(matches!(&p[3], Part::Text{v} if v == "! :_MapleWave: "));
        assert!(matches!(&p[4], Part::Link{url,..} if url == "https://moomu.live/:yt:"));
        assert!(matches!(&p[6], Part::Mention{login,..} if login == "maple"));
        let raw = "12:34 :yt :ytX: :_Unknown: :: 😄:";
        assert_eq!(parts(raw, &GLOBALS), vec![Part::Text { v: raw.into() }]);
    }

    #[test]
    fn native_emotes_take_precedence_and_external_emotes_stay_in_their_channel() {
        let e = Emote { src: "https://example.org/test.webp".into(), srcset: String::new(), w: 28, h: 28, zw: false, by: "7TV", global: false };
        let channel = merge(Map::from([(":yt:".into(), e.clone()), ("MapleWave".into(), e.clone()), ("Layer".into(), Emote { zw: true, ..e })]));
        let picks = picker(&channel);
        assert_eq!(picks.len(), GLOBALS.len() + 1);
        assert!(picks.iter().any(|p| p.code == "MapleWave" && p.e.by == "7TV"));
        assert!(!picks.iter().any(|p| p.code == "Layer"));
        let line = json!({"snippet":{"type":"textMessageEvent", "textMessageDetails":{"messageText":"MapleWave Layer :yt:"}}});
        let me = Me::default();
        let ChatEvent::Msg { parts, .. } = &item_with_emotes(&line, &me, false, &channel)[0] else { panic!() };
        assert!(matches!(&parts[0], Part::Emote{e,layers,..} if e.by=="7TV" && layers.len()==1));
        assert!(matches!(&parts[2], Part::Emote{e,..} if e.by=="YouTube"));
        let ChatEvent::Msg { parts, .. } = &item(&line, &me, false)[0] else { panic!() };
        assert!(matches!(&parts[0], Part::Text{v} if v=="MapleWave Layer "));
    }

    #[test]
    fn paid_comments_and_display_message_fallback_also_render_native_emotes() {
        let me = Me::default();
        let paid = json!({"snippet":{"type":"superChatEvent","superChatDetails":{"userComment":":cat-orange-whistling:"}}});
        let fallback = json!({"snippet":{"type":"textMessageEvent","displayMessage":":yt:"}});
        let ChatEvent::Event { parts, .. } = &item(&paid, &me, false)[0] else { panic!() };
        assert!(matches!(&parts[..], [Part::Emote{code,..}] if code==":cat-orange-whistling:"));
        let ChatEvent::Msg { parts, .. } = &item(&fallback, &me, false)[0] else { panic!() };
        assert!(matches!(&parts[..], [Part::Emote{code,..}] if code==":yt:"));
    }
}
