export function title(text: string): string {
  return text.trim() === "" ? "Untitled" : text.trim();
}
