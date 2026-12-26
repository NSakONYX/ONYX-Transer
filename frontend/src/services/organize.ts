import type { Organize } from "../types/backend";

/** Subfolders for received files. Without one of them, files go directly to the folder. Both apps share this. */
export const organizeChoices: { value: Exclude<Organize, "none">; label: string; example: string }[] = [
  { value: "day", label: "By day", example: "2026-12-26" },
  { value: "month", label: "By month", example: "2026-12" },
  { value: "device", label: "By device", example: "Galaxy-S24-Ultra" },
  { value: "type", label: "By file type", example: "Photos, Videos, Documents" },
  { value: "device_day", label: "By device and day", example: "Galaxy-S24-Ultra/2026-12-26" },
  { value: "device_day_type", label: "By device, day and file type", example: "Galaxy-S24-Ultra/2026-12-26/Photos" },
];
