//! macOS and Linux: a place's own icon, asked per row. Linux's rows never ask.

use crate::volumes::RowIcons;

pub(crate) const ROW_ICONS: RowIcons = crate::icons::get_icon_for_native;
