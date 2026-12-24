# Improving how your own Fusion designs convert, with an AI agent

For someone who wants their own Fusion designs to convert better and has an AI agent to help.
Read [AGENTS.md](../../AGENTS.md) before you change code: it has the build, the checks, and the
pull-request rules.

There are two ways from Fusion to SolidCraft, and it pays to do them in this order:

1. **With the exporter**, a Fusion add-in that reads the design inside Fusion. Its own
   [guide](https://github.com/dutchman-cad/dutchman-export-fusion/blob/main/docs/agents/fusion.md)
   takes you through installing it, exporting your designs, and fixing what is missing.
2. **Without it:** Dutchman reads the saved `.f3d` itself. That is this page. Your export from
   the first round is the reference: it shows what the right answer is.

One session is one design and one gap. You can stop after any step; each one leaves something
useful.

## Your designs stay with you

Your designs, their names, their dimensions, and their reports stay on your computer. Only two
things leave it: the small designs you rebuild for step 5, and the reason a step stopped.

**A reason can hold names from your design**, such as a sketch, a part, or a file. Before you
publish one, replace every name with a word like "the sketch", and leave out every dimension.
When you have the small design from step 5, copy the reason from its report instead.

## Steps

1. **Save the design as a file** (File > Export in Fusion), and keep it beside your export from
   the first round. A design with linked designs is saved as `.f3z`; Dutchman reads that too.
2. **Convert it:**

   ```sh
   dutchman convert part.f3d -o part-direct.sc --json --yes > part-direct.json
   ```

   Exit code 3 means that a design was written, but not all of it.
3. **Read one row.** In `part-direct.json`, look in `history.features` for the first row with
   `"status": "blocked"` whose reason doesn't start with "after the first blocking feature". Note
   its kind and its reason. Leave the rest for later: later rows usually stop because of this one.
   If there is none, go on with step 4: a wrong shape without a blocked step is worth an issue too.
4. **Compare it with the export.** Open both designs. Is the shape the same? Does the export have
   this step as an editable feature? Then its values are the ones that should have been read.
   A reason that names cadmpeg, or something unresolved, is usually about reading the file, which
   is [cadmpeg](https://github.com/cadmpeg/cadmpeg)'s part. Most others are Dutchman's.

   **You can stop here.** Look through the open issues first. If nobody has reported it, open one
   [issue](https://github.com/dutchman-cad/dutchman/issues/new/choose) with the kind of feature,
   the reason without names, your Dutchman version, and a link to the exporter's issue if there is
   one. That is a complete report.
5. **Rebuild the gap small** (Tier 1). Make a new Fusion design with one plain body and this one
   feature, with round numbers, and convert it. If it stops for the same reason, you can share it:
   attach the `.f3d` and its STEP export to the issue, and say that you release both under CC0.
   A `.f3d` can hold the name of your Autodesk account and folder names, so share it only if
   that's fine with you. If it isn't, the steps to draw it are enough.

   **You can stop here.** A small design that shows the gap is the most useful thing you can give.
6. **Find and fix the cause** (Tiers 2 to 4). This needs Rust, and the first build takes a while.
   Follow [Want to go further?](../testing-your-library.md#want-to-go-further), and say in the
   issue that you're working on it, so that nobody does it twice.

## Saving tokens

- Read only the blocked row, not the whole report.
- Search for a few words of the reason, and open only the source file that writes it.
- End each session with three lines in a `notes.md`: what you know, what you ruled out, and what
  comes next. Start the next session by reading only that file.

A small table in `notes.md` keeps both rounds together. It can name your designs, so it stays on
your computer.

| Design | Feature | First stop with the exporter | First stop without it | Link |
|---|---|---|---|---|
| bracket | Shell | none | the reason | the issue |
