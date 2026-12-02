<script lang="rust" module>
	use crate::session::AppliedStyles;
</script>

<script lang="rust">
	struct Props {
		styles: AppliedStyles,
		/// the Computed section under the rules
		computed: bool,
	}
	let Props { styles, computed = true } = $props();
</script>

<div class="pane">
	{#if styles.blocks.is_empty()}
		<text class="empty">No rule in the stylesheet applies to this element.</text>
	{/if}
	{#each styles.blocks as b, bi (bi)}
		{#if b.inherited && (bi == 0 || styles.blocks[bi - 1].source != b.source)}
			<text class="section">{b.source.replacen("inherited", "Inherited", 1)}</text>
		{/if}
		<div class="rule">
			<div class="rule-head">
				<text class="rule-sel">{b.selector}</text>
				<text class="p">{" {"}</text>
				<div class="grow"></div>
				{#if !b.inherited}
					<text class="rule-src">{b.source}</text>
				{/if}
			</div>
			{#each b.decls as d, di (di)}
				<div class="decl" class:overridden={d.overridden}>
					<text class="prop">{d.name}</text>
					<text class="p">:</text>
					<text class="val">{d.value}</text>
					{#if d.important}
						<text class="imp">!important</text>
					{/if}
					<text class="p">;</text>
					{#if let Some(why) = &d.unsupported}
						<text class="tag warn">{why}</text>
					{:else if !d.painted}
						<text class="tag">not drawn yet</text>
					{/if}
				</div>
			{/each}
			<text class="p">{"}"}</text>
		</div>
	{/each}
	{#if computed && !styles.computed.is_empty()}
		<text class="section">Computed</text>
		{#each styles.computed as (k, v, painted) (k.clone())}
			<div class="decl" class:unpainted={!painted}>
				<text class="prop">{k}</text>
				<text class="p">:</text>
				<text class="val">{v}</text>
			</div>
		{/each}
	{/if}
</div>

<style>
	.pane {
		display: flex;
		flex-direction: column;
	}
	.section {
		padding: 8px 0px 4px 0px;
		font-size: 11px;
		font-weight: 700;
		color: var(--muted);
	}
	.empty {
		padding: 10px 0px;
		font-size: 12px;
		color: var(--muted);
	}
	/* rules as written, overridden declarations struck through */
	.rule {
		display: flex;
		flex-direction: column;
		padding: 5px 0px 7px 0px;
		border-bottom: 1px solid var(--border);
		font-family: monospace;
		font-size: 11px;
		line-height: 17px;
	}
	.rule-head {
		display: flex;
		flex-direction: row;
	}
	.grow {
		flex: 1;
	}
	.rule-sel {
		color: var(--tag);
	}
	.rule-src {
		color: var(--muted);
		text-decoration: underline;
	}
	.decl {
		display: flex;
		flex-direction: row;
		align-items: center;
		padding-left: 14px;
		font-family: monospace;
		font-size: 11px;
		line-height: 17px;
	}
	.decl.overridden .prop,
	.decl.overridden .val {
		text-decoration: line-through;
		opacity: 0.5;
	}
	.decl.unpainted {
		opacity: 0.55;
	}
	.prop {
		color: var(--attr);
	}
	.val {
		padding-left: 5px;
		color: var(--value);
	}
	.imp {
		padding-left: 5px;
		color: var(--warn);
	}
	.p {
		color: var(--punct);
	}
	.tag {
		margin-left: 8px;
		padding: 0px 5px;
		border-radius: 3px;
		font-family: system-ui;
		font-size: 10px;
		line-height: 14px;
		color: var(--muted);
		background-color: var(--hover);
	}
	.warn {
		color: var(--warn);
	}
</style>
