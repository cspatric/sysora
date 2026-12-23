#[cfg(feature = "dbus")]
mod collect;
mod settings;
#[cfg(test)]
mod tests;
#[cfg(feature = "dbus")]
mod tracker;

use crate::Collector;
#[cfg(not(feature = "dbus"))]
use crate::not_built::NotBuilt;

#[cfg(feature = "dbus")]
pub use collect::SystemdUnitsCollector;
pub use settings::SystemdUnitsSettings;

#[cfg(feature = "dbus")]
pub(crate) fn build(settings: &SystemdUnitsSettings) -> Box<dyn Collector> {
    Box::new(SystemdUnitsCollector::new(settings.clone()))
}

#[cfg(not(feature = "dbus"))]
pub(crate) fn build(_settings: &SystemdUnitsSettings) -> Box<dyn Collector> {
    Box::new(NotBuilt::new("systemd-units", "dbus"))
}
