import 'package:flutter/material.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/services/network/server_connection.dart';
import 'package:pinepods_mobile/services/network/server_headers.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';

/// Add, change and remove the headers sent to the user's server. Shown on the sign-in
/// screen, where an access proxy may need them for the first connection, and in Settings.
class CustomHeadersSection extends StatelessWidget {
  const CustomHeadersSection({super.key, this.connection});

  final ServerConnection? connection;

  Future<void> _edit(BuildContext context, ServerConnection connection, [ServerHeader? current]) async {
    final saved = await showDialog<ServerHeader>(
      context: context,
      builder: (_) => _HeaderDialog(
        current: current,
        taken: {for (final h in connection.headers) if (h != current) h.name.toLowerCase()},
      ),
    );
    if (saved == null) return;
    await connection.setHeaders([
      for (final h in connection.headers) h == current ? saved : h,
      if (current == null) saved,
    ]);
  }

  @override
  Widget build(BuildContext context) {
    final connection = this.connection ?? ServerConnection.instance;
    final l = L.of(context)!;
    final theme = Theme.of(context);
    return ListenableBuilder(
      listenable: connection,
      builder: (context, _) {
        final headers = connection.headers;
        final overHttp = headers.isNotEmpty &&
            [connection.server, connection.alternate].any((a) => a != null && a.startsWith('http://'));
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(l.custom_headers_description, style: theme.textTheme.bodySmall),
            for (final header in headers)
              ListTile(
                contentPadding: EdgeInsets.zero,
                leading: const Icon(PhosphorIconsRegular.key),
                title: Text(header.name),
                subtitle: const Text('••••••••'),
                trailing: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    IconButton(
                      icon: const Icon(PhosphorIconsRegular.pencilSimple),
                      tooltip: l.edit_header,
                      onPressed: () => _edit(context, connection, header),
                    ),
                    IconButton(
                      icon: const Icon(PhosphorIconsRegular.trash),
                      tooltip: l.remove,
                      onPressed: () => connection.setHeaders([
                        for (final h in connection.headers)
                          if (h != header) h,
                      ]),
                    ),
                  ],
                ),
              ),
            if (overHttp)
              Padding(
                padding: const EdgeInsets.only(top: 8),
                child: Row(
                  children: [
                    Icon(PhosphorIconsRegular.warningCircle, size: 18, color: theme.colorScheme.error),
                    const SizedBox(width: 8),
                    Expanded(child: Text(l.custom_headers_http_warning, style: theme.textTheme.bodySmall)),
                  ],
                ),
              ),
            Align(
              alignment: AlignmentDirectional.centerStart,
              child: TextButton.icon(
                icon: const Icon(PhosphorIconsRegular.plus),
                label: Text(l.add_header),
                onPressed: () => _edit(context, connection),
              ),
            ),
          ],
        );
      },
    );
  }
}

class _HeaderDialog extends StatefulWidget {
  const _HeaderDialog({this.current, required this.taken});

  final ServerHeader? current;
  final Set<String> taken;

  @override
  State<_HeaderDialog> createState() => _HeaderDialogState();
}

class _HeaderDialogState extends State<_HeaderDialog> {
  late final _name = TextEditingController(text: widget.current?.name);
  final _value = TextEditingController();
  final _form = GlobalKey<FormState>();
  bool _visible = false;

  @override
  void dispose() {
    _name.dispose();
    _value.dispose();
    super.dispose();
  }

  String? _message(HeaderProblem? problem) {
    final l = L.of(context)!;
    return switch (problem) {
      null => null,
      HeaderProblem.emptyName => l.header_name_required,
      HeaderProblem.invalidName => l.header_name_invalid,
      HeaderProblem.reservedName => l.header_name_reserved,
      HeaderProblem.emptyValue => l.header_value_required,
      HeaderProblem.invalidValue => l.header_value_invalid,
      HeaderProblem.tooLong => l.header_too_long,
    };
  }

  /// The saved value is never shown again; leaving the field empty keeps it.
  bool get _keepsValue => widget.current != null && _value.text.trim().isEmpty;

  void _save() {
    if (!_form.currentState!.validate()) return;
    Navigator.of(context).pop(
      ServerHeader(_name.text.trim(), _keepsValue ? widget.current!.value : _value.text.trim()),
    );
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    return AlertDialog(
      title: Text(widget.current == null ? l.add_header : l.edit_header),
      content: Form(
        key: _form,
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              TextFormField(
                controller: _name,
                autofocus: widget.current == null,
                autocorrect: false,
                enableSuggestions: false,
                decoration: InputDecoration(
                  labelText: l.header_name,
                  hintText: 'CF-Access-Client-Id', // i18n-ignore
                  errorMaxLines: 3,
                ),
                validator: (value) {
                  final name = (value ?? '').trim();
                  if (widget.taken.contains(name.toLowerCase())) return l.header_name_duplicate;
                  return _message(checkHeaderName(name));
                },
              ),
              const SizedBox(height: 8),
              TextFormField(
                controller: _value,
                autocorrect: false,
                enableSuggestions: false,
                obscureText: !_visible,
                decoration: InputDecoration(
                  labelText: l.header_value,
                  helperText: widget.current == null ? null : l.header_value_unchanged,
                  helperMaxLines: 2,
                  errorMaxLines: 3,
                  suffixIcon: IconButton(
                    icon: Icon(_visible ? PhosphorIconsRegular.eyeSlash : PhosphorIconsRegular.eye),
                    tooltip: _visible ? l.hide_value : l.show_value,
                    onPressed: () => setState(() => _visible = !_visible),
                  ),
                ),
                validator: (value) => _keepsValue ? null : _message(checkHeaderValue((value ?? '').trim())),
                onFieldSubmitted: (_) => _save(),
              ),
            ],
          ),
        ),
      ),
      actions: [
        TextButton(onPressed: () => Navigator.of(context).pop(), child: Text(l.cancel_button_label)),
        TextButton(onPressed: _save, child: Text(l.save)),
      ],
    );
  }
}
