// Rules for messages and replies written by the review assistant.

const CODE = /(```[\s\S]*?```|`[^`\n]*`)/g

/** Outside a closed code fence or code span, `@` is broken up so a reply cannot mention and wake another agent. */
export const unmention = (body: string): string =>
  body
    .split(CODE)
    .map((part, index) => (index % 2 === 1 ? part : part.replaceAll("@", "@\u200B")))
    .join("")
