<script lang="rust">
	struct Props {
		start: i32,
		step: i32,
		label: Option<String>,
	}
	let Props { start, step = 1, label } = $props();

	let mut count = $state(start);
	let doubled = $derived(count * 2);
	let mut log = $state(Vec::<String>::new());

	$effect(|| {
		let c = count;
		log.push(format!("count={c}"));
	});

	let reset = || count = 0;
</script>

<div class="counter">
	<text class="label">{label.clone().unwrap_or_else(|| "Count".into())}: {count} (x2 = {doubled})</text>
	<div class="inc" onclick={|_| count += step}>+{step}</div>
	<div class="reset" onclick={|_| reset()}>reset</div>
	<div class="log">{log.len()} effects</div>
</div>

<style>
	.counter { display: flex; flex-direction: column; }
	.inc:hover { color: red; }
</style>
