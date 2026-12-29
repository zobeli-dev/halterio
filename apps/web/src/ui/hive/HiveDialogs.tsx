// The Hive's dialogs, mounted once in the shell: the sidebar is not always there (a phone's is
// a drawer), and they open from the Overview, a transcript and the Hive page too.

import { BugDialog } from "./BugDialog";
import { SaveTemplateDialog } from "./SaveTemplateDialog";
import { OutcomeDialogs } from "./outcome/OutcomeDialogs";

export function HiveDialogs() {
  return (
    <>
      <BugDialog />
      <SaveTemplateDialog />
      <OutcomeDialogs />
    </>
  );
}
