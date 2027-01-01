Summary: Templates carry a preset prompt and sync without overwriting
New: **Preset prompt in templates.** Write the instructions every thread from a template should start with. The agent reads them once, before the first task, and the conversation shows only the task.
New: `pockymoe thread template sync NAME --device DEVICE` copies templates from another of your devices. Repeating it updates the copy.
Changed: Syncing a template whose name is already taken keeps both and adds the device to the copy's name. If both devices edited a copy, you see the differences and choose a version.
Changed: `pockymoe thread template update` changes only the settings you give it. `--clear` removes one, and an edit based on an outdated version is refused.
Changed: A template that names a harness, model, reasoning effort or DSH run mode this device lacks can still be saved and edited, and says what is missing. Creating a thread from it is refused with the available choices.
Fixed: The ⋯ menu of a template did not respond to clicks or the keyboard inside the device settings window.
Known limits: Preset prompts and the new sync need this runtime on the device that receives the template.
