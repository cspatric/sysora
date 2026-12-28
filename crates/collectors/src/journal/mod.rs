#[cfg(feature = "journal")]
mod collect;
#[cfg(feature = "journal")]
mod entry;
mod event;
#[cfg(feature = "journal")]
mod runner;
mod settings;
#[cfg(test)]
mod tests;

use crate::Collector;
#[cfg(not(feature = "journal"))]
use crate::not_built::NotBuilt;

#[cfg(feature = "journal")]
pub use collect::JournalCollector;
pub use event::JournalEvent;
pub use settings::JournalSettings;

#[cfg(feature = "journal")]
pub(crate) fn build(settings: &JournalSettings) -> Box<dyn Collector> {
    Box::new(JournalCollector::new(settings.clone()))
}

#[cfg(not(feature = "journal"))]
pub(crate) fn build(_settings: &JournalSettings) -> Box<dyn Collector> {
    Box::new(NotBuilt::new("journal", "journal"))
}
