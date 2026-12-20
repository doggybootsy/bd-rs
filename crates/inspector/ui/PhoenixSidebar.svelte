<script lang="rust" module>
 use crate::phoenix_settings::{Panel,send};
 use crate::session::icon;
</script>
<script lang="rust">
 struct Props { panel:Panel }
 let Props { panel }=$props();
</script>
<div class="bd-side" class:theme-dark={!panel.light.get()} class:theme-light={panel.light.get()}>
 <div id="user-settings-sidebar">
  <div id="user-settings-sidebar-scroller" class="bd-vars">
   <div id="bd-heading"><text>BetterDiscord</text><div class="grow"></div><svg src={icon("refresh")} class="refresh" onclick={move |_|send("refresh","")} /></div>
   <div id="us-bd-settings" class="bd-row" class:active={panel.page.get()==1} onclick={move |_|panel.page.set(1)}>
    <svg src={icon("gear")} class="glyph" /><text>Settings</text>
   </div>
   <div id="us-bd-custom-css" class="bd-row" class:active={panel.page.get()==2} onclick={move |_|panel.page.set(2)}>
    <svg src={icon("pencil")} class="glyph" /><text>Custom CSS</text>
   </div>
   <div id="us-bd-themes" class="bd-row" class:active={panel.page.get()==3} onclick={move |_|panel.page.set(3)}>
    <svg src={icon("palette")} class="glyph" /><text>Themes</text>
   </div>
  </div>
 </div>
</div>
<style>
.bd-side, #user-settings-sidebar, #user-settings-sidebar-scroller {display:flex;flex-direction:column;width:100%;height:100%;}
.bd-side {font-family:"Segoe UI";font-size:15px;color:var(--bd-muted);--bd-muted:#a5a7af;--bd-selected:#1d2027;--bd-hover:#20232b;--bd-heading:#fbfbfb;}
#user-settings-sidebar-scroller {padding:6px 0;gap:4px;}
#bd-heading,.bd-row {display:flex;flex-direction:row;align-items:center;gap:9px;padding:0 10px;}
#bd-heading {height:26px;font-size:12px;font-weight:600;}
.grow {flex:1;}
.refresh {width:15px;height:15px;}
.bd-row {height:36px;border-radius:7px;}
.bd-row:hover {background-color:var(--bd-hover);color:var(--bd-heading);}
.bd-row.active {background-color:var(--bd-selected);color:var(--bd-heading);}
.glyph {width:18px;height:18px;}
</style>
