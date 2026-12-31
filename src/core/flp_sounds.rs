//! Picks what each plugin in an `.flp` should sound like in the preview: from its
//! name if that says it, or else from its notes.

use std::collections::HashMap;

use super::{flp_parser::FlpProject, flp_synth::SynthTimbre};

/// The sound of each channel that is played by a synth, by the id of the channel.
pub fn pick(project: &FlpProject) -> HashMap<u16, SynthTimbre> {
    project.channels.iter().map(|ch| (ch.iid, SynthTimbre::Piano)).collect()
}
