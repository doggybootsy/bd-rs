<script lang="rust" module>
 use crate::phoenix_settings::{Panel,PAGES,send,themes,all,save_css};
 use crate::session::icon;
</script>
<script lang="rust">
 struct Props { panel:Panel }
 let Props { panel }=$props();
 let mut query=$state(String::new());
 let mut list=$state(false);
 let mut desc=$state(false);
 let mut sort=$state(false);
 let mut removing=$state(String::new());
 let cards=$derived(themes(panel.model.get(),query.clone(),desc,sort));
</script>
<div class="surface" class:theme-dark={!panel.light.get()} class:theme-light={panel.light.get()} id="user-settings-content-anchor" tabindex="0" onkeydown={move |e| {if e.key.as_deref()==Some("escape"){panel.page.set(0);}}}>
 {#if panel.page.get()>0}
 <div id="user-settings-content" class="page bd-settings bd-vars" style={panel.content.get()}>
  <div class="header" id="bd-settings-header">
   <text>{PAGES[panel.page.get().saturating_sub(1)].1}</text><div class="grow"></div>
   {#if panel.page.get()==3}
   <input class="search" bind:value={query} placeholder={format!("Search {} themes…",panel.model.get()["themes"].as_array().map_or(0,Vec::len))} /><svg class="icon" src={icon("search")} />
   {/if}
  </div>
  <div class="scroll" id="bd-settings-page">
   <div class="center">
    {#if !panel.error.get().is_empty()}<text class="error" onclick={move |_|panel.error.set(String::new())}>{panel.error.get()}</text>{/if}
    {#if panel.page.get()==3}
    <div class="tools">
     <div class="tool" onclick={move |_|send("folder","")}><svg class="icon" src={icon("folder")} /></div>
     <text class="tool" onclick={move |_|all(true)}>✓ All</text>
     <text class="tool" onclick={move |_|all(false)}>× All</text>
     <div class="grow"></div>
     <text class="tool" onclick={|_|sort=!sort}>{if sort {"Sort by: Status"}else{"Sort by: Name"}}</text>
     <text class="tool" onclick={|_|desc=!desc}>{if desc {"Descending ↓"}else{"Ascending ↑"}}</text>
     <div class="mode" class:active={list} onclick={|_|list=true}><svg class="icon" src={icon("rows")} /></div>
     <div class="mode" class:active={!list} onclick={|_|list=false}><svg class="icon" src={icon("grid")} /></div>
    </div>
    <div class="store" onclick={move |_|send("store","")}>
     <svg class="symbol" src={icon("store")} />
     <div class="stack"><text class="name">Open Theme Store</text><text class="sub">Browse community themes on BetterDiscord</text></div>
     <text class="symbol">›</text>
    </div>
    <div class="cards">
    {#each cards.clone() as t (t.file.clone())}
     <div class="card" class:full={list || panel.narrow.get()}>
      <div class="cardhead">
       <svg class="symbol" src={icon("palette")} />
       <div class="stack"><text class="name">{t.name.clone()}</text><text class="sub">{if t.info.is_empty() {"Native theme".to_string()}else{t.info.clone()}}</text></div>
       <div class="switch" class:on={t.on} onclick={move |_|send("toggle",&t.file)}>
        <text class="thumb">{if t.on {"✓"}else{"×"}}</text>
       </div>
      </div>
      <text class="description">{t.description.clone()}</text>
      <div class="actions">
       <text class="sub">{if t.on {"Enabled"}else{"Disabled"}}</text>
       <div class="grow"></div>
       {#if t.file!="bundled"}
        {#if removing==t.file}
         <text class="tool" onclick={|_|removing=String::new()}>Cancel</text>
         <text class="remove" onclick={move |_|{send("archive",&t.file);removing=String::new();}}>Move to Removed</text>
        {:else}
         <div class="edit" onclick={move |_|send("edit",&t.file)}><svg class="icon" src={icon("pencil")} /></div>
         <div class="remove" onclick={move |_|removing=t.file.clone()}><svg class="icon" src={icon("delete")} /></div>
        {/if}
       {/if}
      </div>
     </div>
    {:else}
      <text class="sub">No themes match your search.</text>
    {/each}
    </div>
    {:else if panel.page.get()==1}
     <text class="title">BetterDiscord</text>
     <div class="store" onclick={move |_|send("watch","")}>
      <div class="stack"><text class="name">Automatically reload themes</text><text class="sub">Apply changes when a theme file is saved.</text></div>
      <div class="switch" class:on={panel.model.get()["watch"]==true}><text class="thumb">{if panel.model.get()["watch"]==true {"✓"}else{"×"}}</text></div>
     </div>
     <div class="store" onclick={move |_|send("inspect","")}>
      <div class="stack"><text class="name">Open Inspector</text><text class="sub">Pick a Phoenix element and inspect its native styles.</text></div><text class="symbol">›</text>
     </div>
    {:else}
     <text class="title">Custom CSS</text>
     <div class="store" onclick={move |_|send("custom","")}>
      <div class="stack"><text class="name">Enable custom CSS</text><text class="sub">Apply custom.css after installed themes.</text></div>
      <div class="switch" class:on={panel.model.get()["custom"]==true}><text class="thumb">{if panel.model.get()["custom"]==true {"✓"}else{"×"}}</text></div>
     </div>
     {#if panel.original.get().is_some()}
      <input class="editor" multiline lang="css" line-numbers placeholder="/* Write your CSS here */" bind:value={panel.draft} />
      <div class="tools">
       <text class="sub">{if panel.original.get().as_deref()==Some(panel.draft.get().as_str()) {"Saved"}else{"Unsaved changes"}}</text>
       <div class="grow"></div><text class="tool" onclick={move |_|send("read-css","")}>Reload from disk</text>
       <text class="save" onclick={move |_|save_css(panel)}>Save CSS</text>
      </div>
     {/if}
    {/if}
   </div>
  </div>
 </div>
 {/if}
</div>
<style>
.surface,.page,.stack,.scroll,.center,.card {display:flex;flex-direction:column;}
.surface {width:100%;height:100%;font-size:14px;color:var(--bd-text);font-family:"Segoe UI";}
.page{position:absolute;}
.header,.tools,.store,.cardhead,.actions,.switch,.remove,.cards {display:flex;flex-direction:row;align-items:center;}
.store:hover,.tool:hover,.mode:hover {background-color:var(--bd-hover);color:#fff;}
.symbol{width:20px;height:20px;font-size:19px;color:var(--bd-muted);}
.grow,.stack{flex:1;min-width:0;}
.stack{gap:3px;}
.surface{
 --bd-bg:#1c1f26;--bd-card:#23262e;--bd-field:#16181d;--bd-border:#30333c;
 --bd-heading:#fbfbfb;--bd-text:#d8d9dc;--bd-muted:#a5a7af;--bd-hover:#2b2e36;
 --bd-accent:#5865f2;--bd-ok:#248046;--bd-off:#737780;--bd-err:#da373c;
}
.page{background-color:var(--bd-bg);color:var(--bd-text);
}
.header{color:var(--bd-heading);height:49px;gap:8px;flex-shrink:0;border-bottom:1px solid var(--bd-border);padding:0 60px 0 16px;font-size:16px;font-weight:600;}
.search{width:205px;background-color:var(--bd-field);border:1px solid var(--bd-border);border-radius:6px;padding:6px 10px;font-size:13px;color:var(--bd-heading);}
.scroll{flex:1;min-height:0;align-items:center;overflow:scroll;padding:0 22px;}
.center{width:100%;max-width:696px;flex-shrink:0;padding:64px 0 48px;gap:10px;}
.tools{gap:4px;height:34px;color:var(--bd-muted);font-size:13px;}
.tool,.mode{padding:5px 7px;border-radius:5px;}
.mode{padding:6px;}
.mode.active,.switch.on,.edit{background-color:var(--bd-accent);color:#fff;}
.store,.card{border:1px solid var(--bd-border);background-color:var(--bd-card);border-radius:8px;}
.store{padding:16px;gap:14px;min-height:72px;}
.cards{flex-wrap:wrap;gap:10px;align-items:stretch;}
.card{flex-basis:48%;flex-grow:1;max-width:49.25%;min-width:0;overflow:hidden;}
.card.full{flex-basis:100%;max-width:100%;}
.cardhead{min-height:64px;padding:12px 15px;gap:10px;background-color:var(--bd-card);border-bottom:1px solid var(--bd-border);}
.name{font-weight:600;color:var(--bd-heading);font-size:14px;}
.sub{font-size:12px;color:var(--bd-muted);}
.description{padding:13px 15px;min-height:50px;flex:1;color:var(--bd-text);font-size:14px;}
.actions{padding:0 15px 14px;gap:3px;}
.switch{width:40px;height:24px;padding:3px;border-radius:12px;background-color:var(--bd-off);flex-shrink:0;}
.switch.on{justify-content:flex-end;background-color:var(--bd-ok);}
.thumb{width:18px;height:18px;border-radius:9px;background-color:#fff;color:var(--bd-off);font-weight:700;font-size:13px;text-align:center;}
.switch.on .thumb{color:var(--bd-ok);}
.icon{width:16px;height:16px;}
.edit,.remove{height:28px;padding:4px 9px;border-radius:4px;color:#fff;}
.edit{font-size:16px;}
.remove{background-color:var(--bd-err);}
.title{font-size:22px;font-weight:700;padding-bottom:14px;}
.error{color:var(--bd-err);}
.editor{height:320px;padding:12px;background-color:var(--bd-field);color:var(--bd-heading);font-family:monospace;font-size:14px;border:1px solid var(--bd-border);border-radius:6px;}
.save{padding:7px 14px;border-radius:5px;background-color:var(--bd-accent);color:white;}
</style>
