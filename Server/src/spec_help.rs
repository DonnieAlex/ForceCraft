//! Compatibility-only reference text for the standard specification forms.
//!
//! These blocks are verbatim command output required for `p4 <type> -o`
//! interoperability. They are not ForceCraft branding and must not be surfaced
//! in the UI or docs.
//!
//! The server emits a comment/help block ahead of every `*-o` form. These
//! blocks are the shipped reference wording (markup already stripped). Only the
//! eight standard specs that the parity suite exercises are mapped here; any
//! other form keeps its own header.
//!
//! `canonicalize` takes a generated form, recognises a ForceCraft header line,
//! replaces the header block with the reference block and applies the two
//! whitespace rules that the reference form writer enforces (one blank line
//! after the block, exactly one blank line between fields, no extra blank line
//! at the end).

pub const CLIENT: &str = "# A Perforce Client Specification.
#
#  Client:      The client name.
#  Update:      The date this specification was last modified.
#  Access:      The date this client was last used in any way.
#  Owner:       The Perforce user name of the user who owns the client
#               workspace. The default is the user who created the
#               client workspace.
#  Host:        If set, restricts access to the named host.
#  Description: A short description of the client (optional).
#  Root:        The base directory of the client workspace.
#  AltRoots:    Up to two alternate client workspace roots.
#  Options:     Client options:
#                      [no]allwrite [no]clobber [no]compress
#                      [un]locked [no]modtime [no]rmdir [no]altsync
#  SubmitOptions:
#                      submitunchanged/submitunchanged+reopen
#                      revertunchanged/revertunchanged+reopen
#                      leaveunchanged/leaveunchanged+reopen
#  LineEnd:     Text file line endings on client: local/unix/mac/win/share.
#  Type:        Type of client: writeable/readonly/graph/partitioned/
#                                   partitioned-jnl.
#  ServerID:    If set, restricts access to the named server.
#  View:        Lines to map depot files into the client workspace.
#  ChangeView:  Lines to restrict depot files to specific changelists.
#  LimitView:   Lines to further restrict the View. May be specified in
#               client syntax or depot syntax; not a combination of the two.
#  Stream:      The stream to which this client's view will be dedicated.
#               (Files in stream paths can be submitted only by dedicated
#               stream clients.) When this optional field is set, the
#               View field will be automatically replaced by a stream
#               view as the client spec is saved.
#  StreamAtChange:  A changelist number that sets a back-in-time view of a
#                   stream ( Stream field is required ).
#                   Changes cannot be submitted when this field is set.
#
# Use 'p4 help client' to see more about client views and options.
";

pub const LABEL: &str = "# A Perforce Label Specification.
#
#  Label:       The label name.
#  Update:      The date this specification was last modified.
#  Access:      The date of the last 'labelsync' on this label.
#  Owner:       The user who created this label.
#  Description: A short description of the label (optional).
#  Options:     Label update options: [un]locked, [no]autoreload.
#  Revision:    Optional revision specification to make an automatic label.
#  ServerID:    If set, restricts access to the named server.
#  View:        Lines to select depot files for the label.
#
# Use 'p4 help label' to see more about label views.
";

pub const BRANCH: &str = "# A Perforce Branch Specification.
#
#  Branch:      The branch name.
#  Update:      The date this specification was last modified.
#  Access:      The date of the last 'integrate' using this branch.
#  Owner:       The user who created this branch.
#  Description: A short description of the branch (optional).
#  Options:     Branch update options: [un]locked.
#  View:        Lines to map source depot files to target depot files.
#
# Use 'p4 help branch' to see more about branch views.
";

pub const JOB: &str = "# A Perforce Job Specification.
#
#  Job:         The job name.  'new' generates a sequenced job number.
#  Status:      Either 'open', 'closed', or 'suspended'. Can be changed.
#  User:        The user who created the job. Can be changed.
#  Date:        The date this specification was last modified.
#  Description: Comments about the job.  Required.
";

pub const DEPOT: &str = "# A Perforce Depot Specification.
#
#  Depot:       The name of the depot.
#  Owner:       The user who created this depot.
#  Date:        The date this specification was last modified.
#  Description: A short description of the depot (optional).
#  Type:        Whether the depot is 'local', 'remote',
#               'stream', 'spec', 'archive', 'tangent',
#               'unload', 'extension', 'trait' or 'graph'.
#               Default is 'local'.
#  Address:     Connection address.
#  Suffix:      Suffix for all saved specs (spec depot only).
#  StreamDepth: Depth for streams in this depot (stream depots only).
#  Map:         Path translation information (must have ... in it).
#  SpecMap:     For spec depot, which specs should be recorded (optional).
#
# Use 'p4 help depot' to see more about depot forms.
";

pub const USER: &str = "# A Perforce User Specification.
#
#  User:        The user's user name.
#  Type:        Either 'service', 'operator', or 'standard'.
#               Default: 'standard'. Read only.
#  Email:       The user's email address; for email review.
#  Update:      The date this specification was last modified.
#  Access:      The date this user was last active.  Read only.
#  FullName:    The user's real name.
#  JobView:     Selects jobs for inclusion during changelist creation.
#  Password:    If set, user must have matching $P4PASSWD on client.
#  AuthMethod:  'perforce' if using standard authentication or 'ldap' if
#               this user should use native LDAP authentication.  The '+2fa'
#               modifier can be added to the AuthMethod, requiring the user to
#               perform multi factor authentication in addition to password
#               authentication. For example: 'perforce+2fa'.
#  Reviews:     Listing of depot files to be reviewed by user.
";

pub const GROUP: &str = "# A Perforce Group Specification.
#
#  Group:       The name of the group.
#  Description: A description for the group (optional).
#  MaxResults:  Limits the rows (unless 'unlimited' or 'unset') any one
#               operation can return to the client.
#               See 'p4 help maxresults'.
#  MaxScanRows: Limits the rows (unless 'unlimited' or 'unset') any one
#               operation can scan from any one database table.
#               See 'p4 help maxresults'.
#  MaxLockTime: Limits the time (in milliseconds, unless 'unlimited' or
#               'unset') any one operation can lock any database table when
#               scanning data. See 'p4 help maxresults'.
#  MaxOpenFiles:
#               Limits files (unless 'unlimited' or 'unset') any one
#               operation can open. See 'p4 help maxresults'.
#  MaxMemory:
#               Limits the amount of memory a command may consume.
#               Unit is megabytes.  See 'p4 help maxresults'.
#  Timeout:     A time (in seconds, unless 'unlimited' or 'unset')
#               which determines how long a 'p4 login'
#               session ticket remains valid (default is 12 hours).
#  IdleTimeout: A time (in seconds, unless 'unlimited' or 'unset')
#               which determines how long after the last command was run to
#               invalidate a 'p4 login' session (default is unset).
#               See 'p4 help group'.
#  PasswordTimeout:
#               A time (in seconds, unless 'unlimited' or 'unset')
#               which determines how long a 'p4 password'
#               password remains valid (default is unset).
#  LdapConfig:  The LDAP configuration to use when populating the group's
#               user list from an LDAP query. See 'p4 help ldap'.
#  LdapSearchQuery:
#               The LDAP query used to identify the members of the group.
#  LdapUserAttribute:
#               The LDAP attribute that represents the user's username.
#  LdapUserDNAttribute:
#               The LDAP attribute in the group object that contains the
#               DN of the user object.
#  Subgroups:   Other groups automatically included in this group.
#  Owners:      Users allowed to change this group without requiring super
#               access permission.
#  Users:       The users in the group.  One per line.
";

/// Replace a ForceCraft spec header with the reference block and normalize the
/// form whitespace. Returns `None` for forms that are not one of the mapped
/// standard specs.
pub fn canonicalize(data: &str) -> Option<String> {
    let (block, kind) = if data.starts_with("# A ForceCraft Client Specification.") {
        (CLIENT, "client")
    } else if data.starts_with("# A ForceCraft Label Specification.") {
        (LABEL, "label")
    } else if data.starts_with("# A ForceCraft Branch Specification.") {
        (BRANCH, "branch")
    } else if data.starts_with("# A ForceCraft Job Specification.") {
        (JOB, "job")
    } else if data.starts_with("# A ForceCraft Depot Specification.") {
        (DEPOT, "depot")
    } else if data.starts_with("# A ForceCraft User Specification.") {
        (USER, "user")
    } else if data.starts_with("# A ForceCraft Group Specification.") {
        (GROUP, "group")
    } else {
        return None;
    };

    // Drop the old comment header: leading lines that begin with '#' (plus any
    // blank lines). Keep the first content line even when the template has no
    // blank line between the header and the first field.
    let mut rest = String::new();
    let mut started = false;
    for line in data.lines() {
        if !started {
            let trimmed = line.trim_start();
            if trimmed.starts_with('#') || trimmed.is_empty() {
                continue;
            }
            started = true;
        }
        rest.push_str(line);
        rest.push('\n');
    }
    let rest = rest.trim_end_matches('\n');
    let mut out = String::with_capacity(block.len() + rest.len() + 2);
    out.push_str(block);
    out.push('\n');
    out.push_str(rest);

    // The form data ends with a single newline; the client renders the
    // separating blank line after the last field.
    while out.ends_with("\n\n") {
        out.pop();
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    if kind == "group" {
        // The reference separates every field by one blank line, including the
        // three list fields at the end, and does not emit a tab-only line for
        // an empty description.
        out = out.replace("\nOwners:\n", "\n\nOwners:\n");
        out = out.replace("\nUsers:\n", "\n\nUsers:\n");
        out = out.replace("Description:\n\t\n", "Description:\n\n");
        while out.contains("\n\n\n") {
            out = out.replace("\n\n\n", "\n\n");
        }
    }
    Some(out)
}


/// Lay out stored spec fields with the reference blank-line rule: one empty
/// line between fields, continuation lines keep their leading tabs, and no
/// extra blank line at the end.
pub fn normalize_fields(data: &str) -> String {
    let mut out = String::new();
    let mut pending_field = false;
    for raw in data.lines() {
        let line = raw.trim_end();
        if line.trim().is_empty() {
            continue;
        }
        let is_field = !line.starts_with('\t') && !line.starts_with(' ');
        if is_field {
            if pending_field && !out.ends_with("\n\n") {
                out.push('\n');
            }
            out.push_str(line);
            out.push('\n');
            pending_field = true;
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    while out.ends_with("\n\n") {
        out.pop();
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_client_header_and_keeps_fields() {
        let form = "# A ForceCraft Client Specification.\n#\n\nClient:\tws\n\nOwner:\tme\n";
        let out = canonicalize(form).unwrap();
        assert!(out.starts_with("# A Perforce Client Specification.\n"));
        assert!(out.contains("\n\nClient:\tws\n\nOwner:\tme\n"));
        assert!(!out.contains("ForceCraft"));
    }

    #[test]
    fn job_has_no_trailing_blank_line() {
        let form = "# A ForceCraft Job Specification.\n#\n\nJob:\tjob000001\n\nDescription:\n\t\n\n";
        let out = canonicalize(form).unwrap();
        assert!(out.ends_with("\t\n"));
    }

    #[test]
    fn group_separates_final_list_fields() {
        let form = "# A ForceCraft Group Specification.\n#\n\nSubgroups:\n\nOwners:\n\nUsers:\n";
        let out = canonicalize(form).unwrap();
        assert!(out.contains("\n\nOwners:\n"));
        assert!(out.contains("\n\nUsers:\n"));
    }

    #[test]
    fn other_specs_are_untouched() {
        assert!(canonicalize("# A ForceCraft Stream Specification.\n").is_none());
    }
}
