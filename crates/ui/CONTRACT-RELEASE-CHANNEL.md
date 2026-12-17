# Release channel ordering

The UI cannot reliably prevent an installed beta from being offered an older
release with the current update contract. The provider returns
`UpdateStatus::Available` whenever the installed and selected version IDs differ.
The UI receives version strings and IDs but no reliable publication ordering
or release channel for either build. Version strings cannot establish this
ordering for every project.

Please have the backend compare the installed and candidate builds using
publication order, and return `Current` when the candidate is not newer for
the same target, or expose verified ordering metadata and its comparison rule
in the shared types. The former keeps the decision consistent between update
checks and planning. Add a fixture with a newer installed beta and an older
release selected by the Release channel.
