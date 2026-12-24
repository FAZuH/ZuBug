# Server-side template injection

Our own note; the clone has no router row for this class. The universal
gates in `../SKILL.md` apply: authorized scope only, own accounts, synthetic
data.

## Signals

- Your input comes back inside server-rendered output: a page, email, PDF,
  export or notification.
- A feature lets a user write a template: subject lines, custom messages,
  report layouts, placeholder fields.
- A brace, percent or quote in the input produces an error that names a
  template engine or template syntax.

## Harmless probe

1. Send a plain unique marker and find where it is rendered.
2. Send one multiplication of two uncommon numbers, `7919*7907`, inside the
   delimiters the stack suggests: double curly braces, `${...}`, `<%= ... %>`,
   `#{...}` or single braces. Arithmetic only: no function calls, no object
   or property access.
3. `62615533` in the raw response or delivered document means the server
   evaluated the input. The expression echoed back as text does not.
4. Control: send the same text with the delimiters broken. The product must
   not appear.
5. If the product appears only in the browser's DOM, the evaluation is
   client-side: treat it as cross-site scripting instead.

Try only the few syntaxes the fingerprint supports, then decide.

## When to stop

- Evaluated result plus a clean control is the boundary proof. Stop there.
- Do not go on to read objects, configuration, environment or files, or to run
  commands, to raise the impact. Report further reach as unproven; a further
  step needs the program's rules to allow it and an approval first.
- A stored template can render for other people. Trigger it only toward your
  own accounts, and remove it afterwards. If you cannot control who receives
  it, do not save it.
- A server error, hang or visible instability ends the probing.
