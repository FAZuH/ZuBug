// Copy that works without the Clipboard API, which plain HTTP does not have.

export interface CopyHost {
  writeText?: (text: string) => Promise<void>;
  /** The old way: select a hidden text box and ask the browser to copy it. */
  copyBySelection: (text: string) => boolean;
}

function browserHost(): CopyHost {
  return {
    writeText: navigator.clipboard && ((text) => navigator.clipboard.writeText(text)),
    copyBySelection(text) {
      const focused = document.activeElement as HTMLElement | null;
      const box = document.createElement("textarea");
      box.value = text;
      box.readOnly = true;
      box.style.cssText = "position:fixed;top:0;left:0;opacity:0;font-size:16px";
      document.body.appendChild(box);
      box.select();
      box.setSelectionRange(0, text.length);
      let ok = false;
      try {
        ok = document.execCommand("copy");
      } catch {
        ok = false;
      }
      box.remove();
      focused?.focus();
      return ok;
    },
  };
}

/** False: nothing was copied, show the text for the owner to copy by hand. */
export async function copyText(text: string, host: CopyHost = browserHost()): Promise<boolean> {
  if (host.writeText) {
    try {
      await host.writeText(text);
      return true;
    } catch {
      // Refused: try the old way.
    }
  }
  return host.copyBySelection(text);
}
