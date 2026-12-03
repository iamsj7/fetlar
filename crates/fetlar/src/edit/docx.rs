use super::{Ctx, Edit};
use crate::error::{invalid, Result};

pub(super) fn apply(_ctx: &mut Ctx, _edits: &[Edit]) -> Result<()> {
    Err(invalid("not yet"))
}
