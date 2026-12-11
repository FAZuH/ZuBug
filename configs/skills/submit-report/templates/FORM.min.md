---
# Platform form fields. Never pasted. Drop a key the platform does not have.
platform: <hackerone | bugcrowd>
target: <program scope row, exact>
asset: <asset>
weakness: <weakness picker entry (HackerOne) | VRT node (Bugcrowd)>
cwe: CWE-<id> (<name>)
severity: <rating>; <score> (CVSS <version> <vector>)
title: <one line: artifact, version, concrete effect>
---

## Summary

<One short paragraph: the mechanism, who the attacker is, which component
acts for the attacker and with whose rights, the impact, the precondition.>

Affected version: <commit, tag or package@version>

## Description

<Root cause with file:line and permalinks. How the input flows to the sink.
The check that is missing.>

<Optional last paragraph: limits, such as what was not run or that the
reproduction is local only.>

## Impact

- <concrete outcome the PoC showed>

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