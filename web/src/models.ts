// The models the session offers, as a message says them: the gateway's list, asked once the session is there
// (`settings_changed`), takes the place of the list the session began with.

/** The model names a message lists; none when it lists none. */
export function listedModels(m: { models?: unknown }): string[] | undefined {
  if (!Array.isArray(m.models)) return undefined;
  const names = m.models.filter((n): n is string => typeof n === "string" && n !== "");
  return names.length > 0 ? names : undefined;
}
