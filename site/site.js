const copy = document.querySelector("#copy");
const command = copy.previousElementSibling;
const feedback = copy.nextElementSibling;
let clearFeedback;

copy.hidden = false;
copy.addEventListener("click", async () => {
	try {
		await navigator.clipboard.writeText(command.textContent);
		feedback.textContent = "Copied!";
	} catch {
		getSelection().selectAllChildren(command);
		feedback.textContent = "Selected — copy manually";
	}
	clearTimeout(clearFeedback);
	clearFeedback = setTimeout(() => feedback.textContent = "", 2200);
});

const panel = document.querySelector(".panel");
const steps = [...panel.querySelectorAll("[data-state]")];
const [free, pending] = panel.querySelectorAll(".values b");
const note = panel.querySelector(".display p");
const next = panel.querySelector(".next");
const fix = panel.querySelector(".fix");
const notes = [
	"The sender starts with one free slot and no packet in flight.",
	"Sending a packet takes the only slot. The sender is waiting for an ACK.",
	"The ACK frees the slot, but the packet is still marked pending.",
	"The duplicate ACK frees the same slot again. Two free slots break the one-slot rule.",
];

let position;
let fixed = false;

function show(index) {
	position = index;
	steps.forEach((step, i) => step.setAttribute("aria-pressed", i === index));
	const [, slots, waiting] = steps[index].dataset.state.split(" ");
	const repaired = fixed && index === 2;
	free.textContent = slots;
	pending.textContent = repaired ? "false" : waiting;
	note.textContent = repaired
		? "With self.pending = false; the first ACK clears the packet. A duplicate is now disabled."
		: notes[index];
	next.firstChild.textContent = index === (fixed ? 2 : 3) ? "Replay " : "Next step ";
}

steps.forEach((step, i) => {
	step.setAttribute("aria-label", `Step ${i}, ${step.textContent}`);
	step.addEventListener("click", () => show(i));
});
next.addEventListener("click", () => show((position + 1) % (fixed ? 3 : 4)));
fix.addEventListener("click", () => {
	fixed = !fixed;
	panel.classList.toggle("fixed", fixed);
	panel.querySelector(".verdict").textContent = fixed ? "Passed · 2 states" : "Failed in 3 steps";
	fix.textContent = fixed ? "Undo fix" : "Apply fix";
	steps[3].disabled = fixed;
	show(fixed ? 2 : 3);
});

show(3);
panel.querySelector(".player").hidden = false;
