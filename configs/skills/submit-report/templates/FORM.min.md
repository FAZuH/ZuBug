---
# Platform form fields. Never pasted. Keys: target, asset, weakness, cwe,
# severity, title (all required) and platform (optional).
# CVSS findings: severity_type + cvss_vector live in the finding record;
# copy rating/score from `get_record` derived values, never by hand.
platform: <hackerone | bugcrowd>
# The target value is the scope row that covers the tested asset (@zubug-scope).
# When the two differ, the Summary names the tested asset.
target: <covering scope row, as written>
asset: <asset>
weakness: <weakness picker entry (HackerOne) | VRT node (Bugcrowd)>
cwe: CWE-<id> (<name>)
severity: <rating>; <score> (CVSS <version> <vector>)
title: <one line: artifact, concrete effect; no version>
---

## Summary

<One short paragraph: the mechanism, who the attacker is, which component
acts for the attacker and with whose rights, the impact, the precondition.>

<Optional: one Mermaid diagram of the flow. At most one in the form, and
only here.>

Affected version: <commit, tag or package@version>

## Description

<Root cause with file:line and permalinks. How the input flows to the sink.
The check that is missing.>

<Optional last paragraph: limits that constrain a claim, such as what was
not run, a prerequisite not shown, or a privilege not claimed. Omit it when
nothing constrains a claim; do not state that the reproduction is local or
synthetic when the steps already show the setup.>

## Steps to reproduce

1. <action>

   ```bash
   <command>
   # expected: <what a correct system prints>
   # actual: <what it printed>
   ```

2. <negative control: the same action without the payload>

   ```bash
   <command>
   # expected: <no effect>
   # actual: <what it printed>
   ```

## Suggested fix

<Optional: the minimal correct fix, naming the function and the check.>

## Impact

- <concrete outcome the PoC showed>