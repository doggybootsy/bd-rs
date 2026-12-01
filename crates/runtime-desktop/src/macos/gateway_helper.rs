// Help the gateway start faster

use betterdiscord::apple::image::Image;
use betterdiscord::{arm64, hook};

const LDR_X8_X0_78: u32 = 0xF940_3C08;
const CMP_X8_3: u32 = 0xF100_0D1F;
const CSET_W0_NE: u32 = 0x1A9F_07E0;
const AND_W_W0_FF: u32 = 0x1200_1C00;
const CMP_W_2: u32 = 0x7100_081F;

const MOV_W0_2: u32 = 0x5280_0040;
const RET: u32 = 0xD65F_03C0;

fn is_bne(w: u32) -> bool {
    w & 0xFF00_001F == 0x5400_0001
}
fn is_cmp_w_2(w: u32) -> bool {
    w & 0xFFFF_FC1F == CMP_W_2
}

fn find_reader(img: &Image) -> Option<usize> {
    let text = img.text();
    let code = unsafe { text.bytes() };
    let n = code.len() / 4;
    let w = |i: usize| arm64::read(code, i * 4);

    for i in 0..n.saturating_sub(3) {
        if w(i) != LDR_X8_X0_78 || w(i + 1) != CMP_X8_3 || !is_bne(w(i + 2)) {
            continue;
        }
       
        let mut cset_at = None;
        for j in i + 3..(i + 20).min(n) {
            if w(j) == CSET_W0_NE {
                cset_at = Some(j);
                break;
            }
        }

        let Some(cset) = cset_at else { continue };

        for j in i + 3..cset {
            let pc = text.addr + j * 4;
            let Some((true, callee)) = arm64::decode_b(w(j), pc) else { continue };

            let mut ok = false;
            for k in (j + 1)..cset {
                let wk = w(k);
                if is_cmp_w_2(wk) {
                    ok = true;
                    break;
                }
               
                if let Some((true, helper)) = arm64::decode_b(wk, text.addr + k * 4) {
                    if let Some(off) = helper.checked_sub(text.addr) {
                        let h = off / 4;
                        if h + 1 < n && w(h) & 0xFFFF_FC00 == AND_W_W0_FF && is_cmp_w_2(w(h + 1)) {
                            ok = true;
                            break;
                        }
                    }
                }
            }

            if ok {
                return img.function_containing(callee).or(Some(callee));
            }
        }
    }

    None
}

pub fn improve() {
    let Some(img) = Image::main() else { return; };

    let Some(reader) = find_reader(&img) else { return; };

    unsafe { hook::overwrite(reader, &[MOV_W0_2, RET]).ok(); };
}
