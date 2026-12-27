import { expect, test } from "bun:test";

import {
  assignmentWords,
  machineNames,
  parseMachines,
  problemWords,
  warningWords,
} from "./machines";

test("reads the machine list and keeps the words the server sent", () => {
  const body = {
    count: 2,
    total: 2,
    machines: [
      {
        name: "hunt-box-1",
        healthy: false,
        problems: ["context_watch"],
        last_check_in: "2026-01-05T11:30:05Z",
        zb_version: "0.7.0",
        auto_accept: false,
        excluded: false,
        assignment: { coordinator: true, orchestrator: true },
        warnings: [{ kind: "woken_without_work", session: "ses_a1", at: "2026-01-05T11:00:00Z" }],
        subagent_cap: 2,
        work_blocked: null,
      },
      { name: "hunt-box-2", healthy: true, excluded: true, subagent_cap: null, work_blocked: "no_subagent_cap" },
      { healthy: true },
      null,
    ],
  };
  expect(parseMachines(body)).toEqual([
    {
      name: "hunt-box-1",
      healthy: false,
      problems: ["context_watch"],
      last_check_in: "2026-01-05T11:30:05Z",
      zb_version: "0.7.0",
      auto_accept: false,
      excluded: false,
      assignment: { coordinator: true, orchestrator: true },
      warnings: [{ kind: "woken_without_work", session: "ses_a1", at: "2026-01-05T11:00:00Z" }],
      subagent_cap: 2,
      work_blocked: null,
    },
    {
      name: "hunt-box-2",
      healthy: true,
      problems: [],
      last_check_in: "",
      zb_version: "",
      auto_accept: false,
      excluded: true,
      assignment: { coordinator: false, orchestrator: false },
      warnings: [],
      subagent_cap: null,
      work_blocked: "no_subagent_cap",
    },
  ]);
});

test("subagent_cap and work_blocked read as null when absent or malformed", () => {
  const list = parseMachines({ machines: [{ name: "hunt-box-1", subagent_cap: "2", work_blocked: 5 }] }) ?? [];
  expect(list[0]).toMatchObject({ subagent_cap: null, work_blocked: null });
});

test.each([[{}], [null], [{ machines: "" }]])("%p is not a machine list", (body) => {
  expect(parseMachines(body)).toBeNull();
});

test.each([
  ["no_check_in", "not checking in"],
  ["version", "wrong zb version"],
  ["workspace", "no workspace"],
  ["model", "no model"],
  ["context_watch", "context watch not loaded"],
  ["new_problem", "new_problem"],
  ["__proto__", "__proto__"],
  ["constructor", "constructor"],
  ["toString", "toString"],
  ["hasOwnProperty", "hasOwnProperty"],
])("problem %s is worded %p", (code, words) => {
  expect(problemWords(code)).toBe(words);
});

test.each([
  ["woken_without_work", "woken without work"],
  ["gave_up", "gave up"],
  ["new_warning", "new_warning"],
  ["__proto__", "__proto__"],
  ["constructor", "constructor"],
  ["toString", "toString"],
])("warning %s is worded %p", (kind, words) => {
  expect(warningWords(kind)).toBe(words);
});

test("the problem and warning words never say lane, expired or lapsed", () => {
  const words = [
    ...["no_check_in", "version", "workspace", "model", "context_watch"].map(problemWords),
    ...["woken_without_work", "gave_up"].map(warningWords),
  ].join(" ");
  expect(words).not.toMatch(/lane|expired|lapsed/i);
});

test("assigned work lists coordinator and foreman, or none", () => {
  expect(assignmentWords({ coordinator: true, orchestrator: false })).toBe("coordinator");
  expect(assignmentWords({ coordinator: false, orchestrator: true })).toBe("foreman");
  expect(assignmentWords({ coordinator: true, orchestrator: true })).toBe("coordinator, foreman");
  expect(assignmentWords({ coordinator: false, orchestrator: false })).toBe("");
});

test("machineNames keeps the server order", () => {
  const list = parseMachines({ machines: [{ name: "b" }, { name: "a" }] }) ?? [];
  expect(machineNames(list)).toEqual(["b", "a"]);
});
