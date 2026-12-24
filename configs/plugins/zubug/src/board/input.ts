// What the tools are given, checked.
const MAX_TEXT = 10_000

export type Input = Record<string, unknown>

export const optional = (value: unknown): string | undefined =>
  typeof value === "string" && value.trim() ? value.trim() : typeof value === "number" ? String(value) : undefined

export function required(input: Input, field: string, why: string): string {
  const value = optional(input[field])
  if (!value) throw new Error(`${field} is required: ${why}`)
  if (value.length > MAX_TEXT) throw new Error(`${field} is ${value.length} characters; a post holds ${MAX_TEXT}. Shorten it.`)
  return value
}

export const listOf = (value: unknown): unknown[] =>
  Array.isArray(value) ? value : value === undefined || value === "" ? [] : [value]

export function shaped(input: Input, field: string, shape: RegExp, how: string): string | undefined {
  const value = optional(input[field])
  if (value !== undefined && !shape.test(value)) throw new Error(`${field} "${value}" does not fit: ${how}`)
  return value
}

export function wholeNumber(input: Input, field: string, min: number, max: number): number | undefined {
  if (input[field] === undefined || input[field] === "") return undefined
  const value = Number(input[field])
  if (!Number.isInteger(value) || value < min || value > max)
    throw new Error(`${field} must be a whole number from ${min} to ${max}`)
  return value
}
