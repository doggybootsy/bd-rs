<script lang="rust" module>
	use crate::session::{Session, Shared, VNode};
</script>

<script lang="rust">
	struct Props {
		node: Shared<VNode>,
		depth: u32,
	}
	let Props { node, depth } = $props();
	let session = get_context::<Session>().unwrap();

	let id = $derived(node.data.id);
	let has_kids = $derived(!node.children.is_empty());
	let open = $derived(has_kids && Session::is_open(session.view_open, id, true));
	let selected = $derived(session.view_selected.get() == Some(id));
</script>

<div
	class="row"
	class:selected
	class:dim={node.data.hidden}
	style={format!("padding-left: {}px", 8 + depth * 14)}
	onclick={move |_| session.select_view(Some(id))}
>
	{#if has_kids}
		<div class="caret" onclick={move |e| {
			e.stop();
			Session::toggle(session.view_open, id, true)
		}}>{if open { "▼" } else { "▶" }}</div>
	{:else}
		<div class="caret"></div>
	{/if}
	<text class="class" class:gpui={node.data.class.contains("GPUI")}>{node.data.class}</text>
	{#if let Some(l) = &node.data.layer_class}
		<text class="layer">{l}</text>
	{/if}
	{#if let Some(i) = &node.data.identifier}
		<text class="ident">#{i}</text>
	{/if}
	{#if selected}
		<text class="dollar">== $0</text>
	{/if}
</div>
{#if open}
	{#each node.children as c (c.data.id)}
		<ViewRow node={c} depth={depth + 1} />
	{/each}
{/if}

<style>
	.row {
		display: flex;
		flex-direction: row;
		align-items: center;
		padding-right: 10px;
		min-height: 18px;
		font-family: monospace;
		font-size: 11px;
	}
	.row:hover {
		background-color: var(--row-hover);
	}
	.row.selected {
		background-color: var(--selected);
	}
	.row.dim {
		opacity: 0.5;
	}
	.caret {
		width: 12px;
		font-size: 8px;
		color: var(--muted);
		flex-shrink: 0;
	}
	.class {
		color: var(--tag);
		flex-shrink: 0;
	}
	.class.gpui {
		color: var(--ok);
	}
	.layer {
		color: var(--attr);
		padding-left: 7px;
		flex-shrink: 0;
	}
	.ident {
		color: var(--value);
		padding-left: 7px;
		flex-shrink: 0;
	}
	.dollar {
		color: var(--muted);
		padding-left: 7px;
		flex-shrink: 0;
	}
</style>
