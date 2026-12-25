import { inTauri, registerMock } from "../shared/ipc";
import { mockItems } from "../shared/mock";

if (!inTauri) {
  for (const c of ["item_copy", "item_open", "item_reveal", "item_delete", "item_start_drag"]) registerMock(c, () => undefined);
  // Zum Ansehen: „leer“ in der Adresse zeigt den leeren Verlauf, „viele“ einen mit 1500 Aufnahmen.
  const address = globalThis.location?.href ?? "";
  if (/leer/.test(address)) registerMock("list_items", () => []);
  if (/viele/.test(address)) {
    const items = Array.from({ length: 1500 }, (_, n) => {
      const item = mockItems[n % mockItems.length];
      return { ...item, id: `${n}`.padStart(8, "0") + item.id.slice(8), createdAt: mockItems[0].createdAt - n * 1_600_000 };
    });
    registerMock("list_items", () => items);
  }
}
