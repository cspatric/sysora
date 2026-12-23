use super::Rendered;
use crate::html::{Html, fixed_path};

pub(crate) fn page() -> Rendered {
    let mut html = Html::new();
    html.raw(
        "<h1>What this Console does not do</h1>\
         <p>This page says plainly what is missing, so that an empty screen is never mistaken for a healthy fleet.</p>\
         <h2>Not shown, because the Hub does not hold it</h2><ul>\
         <li>Findings on their own. The Hub stores them but has no route that reads them, so a finding appears only as a member of an incident.</li>\
         <li>Series values and charts. The Hub keeps the last status document of each host, not the series.</li>\
         <li>Shadow records of models. The agent does not send them to the Hub.</li>\
         <li>The version of a model. Case file schema 1 records the policy and the table version, not a model version.</li>\
         <li>Case files of incidents that the agent never investigated.</li>\
         </ul><h2>Not built into this Console</h2><ul>\
         <li>Any change. Nothing here acknowledges, silences, resolves, enrolls, revokes or configures. It only reads.</li>\
         <li>Live updates. There is no JavaScript, so a page shows the data of the moment it was made; reload it.</li>\
         <li>Client authentication on its own listener. It listens only on a loopback address or a Unix socket, and it refuses any other address when it starts. For access from another machine use SSH port forwarding or a reverse proxy that authenticates.</li>\
         <li>Several tenants in one process. One Console reads one tenant, fixed when it starts.</li>\
         <li>Charts, alert rules, saved views and dashboards you build yourself. This is not a dashboard builder, and it replaces no external monitoring tool.</li>\
         <li>Search. Lists are paged, newest first, and filtered only by host and by open state.</li>\
         </ul><h2>What an empty value means</h2>\
         <p>The words no data mean that the Hub has no value to show: the host never reported it, or the agent left it out. They never mean zero.</p><p>",
    );
    html.link(&fixed_path("/"), "Back to the fleet", 40).raw("</p>");
    Rendered::ok("Unsupported", html)
}
