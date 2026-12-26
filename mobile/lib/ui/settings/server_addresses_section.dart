import 'package:flutter/material.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/network/server_connection.dart';
import 'package:pinepods_mobile/services/network/server_identity.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/settings/settings_section_label.dart';

/// The second address of the user's server, and which of the two to prefer.
class ServerAddressesSection extends StatefulWidget {
  const ServerAddressesSection({super.key, this.connection});

  final ServerConnection? connection;

  @override
  State<ServerAddressesSection> createState() => _ServerAddressesSectionState();
}

class _ServerAddressesSectionState extends State<ServerAddressesSection> {
  ServerConnection get _connection => widget.connection ?? ServerConnection.instance;
  bool _busy = false;

  Future<void> _busyWhile(Future<void> Function() action) async {
    setState(() => _busy = true);
    try {
      await action();
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  void _snack(String message) {
    if (mounted) ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(message)));
  }

  Future<void> _edit() async {
    final address = await showDialog<String>(
      context: context,
      builder: (_) => _AddressDialog(current: _connection.alternate, server: _connection.server!),
    );
    if (address == null || address == _connection.alternate || !mounted) return;
    final l = L.of(context)!;
    await _busyWhile(() async {
      switch (await _connection.setAlternate(address)) {
        case AddressCheck.ok:
          break;
        case AddressCheck.unreachable:
          _snack(l.address_saved_unreachable);
        case AddressCheck.unconfirmed:
          _snack(l.address_saved_unconfirmed);
        case AddressCheck.notPinepods:
          _snack(l.address_not_pinepods);
        case AddressCheck.differentServer:
          _snack(l.address_different_server);
      }
    });
  }

  Future<void> _useAnyway(String address) async {
    final l = L.of(context)!;
    final agreed = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(l.use_address_anyway_title),
        content: Text(l.use_address_anyway_body(address)),
        actions: [
          TextButton(onPressed: () => Navigator.of(context).pop(false), child: Text(l.cancel_button_label)),
          TextButton(onPressed: () => Navigator.of(context).pop(true), child: Text(l.use_address_anyway)),
        ],
      ),
    );
    if (agreed == true) await _busyWhile(() => _connection.trust(address));
  }

  String? _status(AppLocalizations l, String address) {
    if (address == _connection.activeAddress) return l.address_in_use;
    return switch (_connection.results[address]) {
      AddressCheck.ok => l.address_available,
      AddressCheck.unreachable => l.address_unreachable,
      AddressCheck.notPinepods => l.address_not_pinepods,
      AddressCheck.differentServer => l.address_different_server,
      AddressCheck.unconfirmed => l.address_unconfirmed,
      null => null,
    };
  }

  Widget _addressTile(AppLocalizations l, IconData icon, String title, String address, {VoidCallback? onEdit}) {
    final status = _status(l, address);
    final result = _connection.results[address];
    final mayTrust = _connection.activeAddress == null &&
        (result == AddressCheck.differentServer || result == AddressCheck.unconfirmed);
    return ListTile(
      leading: Icon(icon, color: address == _connection.activeAddress ? Colors.green : null),
      title: Text(title),
      subtitle: Text([address, ?status].join('\n')),
      trailing: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (mayTrust) TextButton(onPressed: _busy ? null : () => _useAnyway(address), child: Text(l.use_address_anyway)),
          if (onEdit != null) ...[
            IconButton(
              icon: const Icon(PhosphorIconsRegular.pencilSimple),
              tooltip: l.second_server_address,
              onPressed: _busy ? null : onEdit,
            ),
            IconButton(
              icon: const Icon(PhosphorIconsRegular.trash),
              tooltip: l.remove,
              onPressed: _busy ? null : () => _busyWhile(() => _connection.setAlternate(null)),
            ),
          ],
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    return ListenableBuilder(
      listenable: _connection,
      builder: (context, _) {
        final server = _connection.server;
        final alternate = _connection.alternate;
        if (server == null) return const SizedBox.shrink();
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            SettingsDividerLabel(label: l.server_addresses),
            const Divider(),
            if (_busy) const LinearProgressIndicator(),
            if (alternate == null)
              ListTile(
                leading: const Icon(PhosphorIconsRegular.swap),
                title: Text(l.second_server_address),
                subtitle: Text(l.second_server_address_description),
                trailing: TextButton(onPressed: _busy ? null : _edit, child: Text(l.add)),
              )
            else ...[
              _addressTile(l, PhosphorIconsRegular.hardDrives, l.server_address_main, server),
              _addressTile(l, PhosphorIconsRegular.swap, l.second_server_address, alternate, onEdit: _edit),
              ListTile(
                title: Text(l.preferred_address),
                subtitle: Text(l.preferred_address_description),
                trailing: DropdownButton<bool>(
                  value: _connection.preferAlternate,
                  underline: Container(),
                  items: [
                    DropdownMenuItem(value: false, child: Text(l.server_address_main)),
                    DropdownMenuItem(value: true, child: Text(l.second_server_address)),
                  ],
                  onChanged: (value) {
                    if (value != null) _connection.setPreferAlternate(value);
                  },
                ),
              ),
              MergeSemantics(
                child: ListTile(
                  title: Text(l.preferred_address_local_only),
                  subtitle: Text(l.preferred_address_local_only_description),
                  trailing: Switch.adaptive(
                    value: _connection.preferredLocalOnly,
                    onChanged: _connection.setPreferredLocalOnly,
                  ),
                ),
              ),
              Padding(
                padding: const EdgeInsets.symmetric(horizontal: 8),
                child: TextButton.icon(
                  icon: const Icon(PhosphorIconsRegular.arrowsClockwise),
                  label: Text(l.check_again),
                  onPressed: _busy ? null : () => _busyWhile(() => _connection.recheck(again: true)),
                ),
              ),
            ],
          ],
        );
      },
    );
  }
}

/// [ServerAddressesSection] on its own page, for the notice that asks for a decision.
class ServerAddressesPage extends StatelessWidget {
  const ServerAddressesPage({super.key});

  @override
  Widget build(BuildContext context) => Scaffold(
        appBar: AppBar(title: Text(L.of(context)!.server_addresses)),
        body: ListView(children: const [ServerAddressesSection()]),
      );
}

class _AddressDialog extends StatefulWidget {
  const _AddressDialog({this.current, required this.server});

  final String? current;
  final String server;

  @override
  State<_AddressDialog> createState() => _AddressDialogState();
}

class _AddressDialogState extends State<_AddressDialog> {
  late final _address = TextEditingController(text: widget.current);
  final _form = GlobalKey<FormState>();

  @override
  void dispose() {
    _address.dispose();
    super.dispose();
  }

  void _save() {
    if (!_form.currentState!.validate()) return;
    Navigator.of(context).pop(ServerConnection.parseAddress(_address.text));
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    return AlertDialog(
      title: Text(l.second_server_address),
      content: Form(
        key: _form,
        child: TextFormField(
          controller: _address,
          autofocus: true,
          autocorrect: false,
          keyboardType: TextInputType.url,
          decoration: const InputDecoration(hintText: 'http://192.168.1.10:8040', errorMaxLines: 3),
          validator: (value) {
            final address = ServerConnection.parseAddress(value ?? '');
            if (address == null) return l.url_must_start_with_http;
            return address == widget.server ? l.address_same_as_sign_in : null;
          },
          onFieldSubmitted: (_) => _save(),
        ),
      ),
      actions: [
        TextButton(onPressed: () => Navigator.of(context).pop(), child: Text(l.cancel_button_label)),
        TextButton(onPressed: _save, child: Text(l.save)),
      ],
    );
  }
}
