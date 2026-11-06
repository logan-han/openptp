// What OpenPTP says about a camera that only allows copying over USB: one that doesn't list
// DeleteObject among its operations, as some cameras' firmware chooses. It's how the camera
// works, not something that went wrong, so the wording stays calm.

/** The badge next to the camera's name. */
export const COPY_ONLY_BADGE = "Copy only";

export const COPY_ONLY_TITLE = "This camera only allows copying";

export const COPY_ONLY_BODY =
  "It doesn't let computers delete or move photos over USB. Copy what you want to keep, then delete or format in the camera itself.";

/** The badge's tooltip: the whole note in one line. */
export const COPY_ONLY_TIP = `${COPY_ONLY_TITLE}. ${COPY_ONLY_BODY}`;

/** What the viewer says when Delete is pressed on such a camera. */
export const COPY_ONLY_DELETE_HINT = `${COPY_ONLY_TITLE}. Delete photos in the camera itself.`;
