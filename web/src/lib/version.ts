export type ServerVersion = {
  apiVersion: string;
  protocolVersion: string;
};

function scalarText(v: unknown): string {
  if (typeof v === "string") return v.trim();
  if (typeof v === "number" && Number.isFinite(v)) return String(v);
  return "";
}

export function serverVersionOf(body: unknown): ServerVersion | null {
  if (body === null || typeof body !== "object") return null;
  const fields = body as Record<string, unknown>;
  const apiVersion = scalarText(fields.api_version);
  if (!apiVersion) return null;
  return { apiVersion, protocolVersion: scalarText(fields.protocol_version) };
}
