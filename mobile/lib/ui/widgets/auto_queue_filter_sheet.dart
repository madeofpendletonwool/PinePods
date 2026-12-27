import 'package:flutter/material.dart';
import 'package:pinepods_mobile/entities/auto_queue_filter.dart';
import 'package:pinepods_mobile/l10n/L.dart';

/// Edit a podcast's auto-queue filter. `save` returns the filter as the server stored it, and an
/// error keeps the sheet open. Null when dismissed.
Future<AutoQueueFilter?> showAutoQueueFilterSheet(
  BuildContext context,
  AutoQueueFilter current,
  Future<AutoQueueFilter> Function(AutoQueueFilter) save,
) {
  return showModalBottomSheet<AutoQueueFilter>(
    context: context,
    isScrollControlled: true,
    showDragHandle: true,
    builder: (_) => _AutoQueueFilterSheet(current: current, save: save),
  );
}

class _AutoQueueFilterSheet extends StatefulWidget {
  final AutoQueueFilter current;
  final Future<AutoQueueFilter> Function(AutoQueueFilter) save;

  const _AutoQueueFilterSheet({required this.current, required this.save});

  @override
  State<_AutoQueueFilterSheet> createState() => _AutoQueueFilterSheetState();
}

class _AutoQueueFilterSheetState extends State<_AutoQueueFilterSheet> {
  late final _phrases = TextEditingController(text: widget.current.skipPhrases.join('\n'));
  late final _min = TextEditingController(text: widget.current.minMinutes?.toString() ?? '');
  late final _max = TextEditingController(text: widget.current.maxMinutes?.toString() ?? '');
  bool _saving = false;
  String? _error;

  @override
  void dispose() {
    _phrases.dispose();
    _min.dispose();
    _max.dispose();
    super.dispose();
  }

  Future<void> _save() async {
    setState(() {
      _saving = true;
      _error = null;
    });
    try {
      final stored = await widget.save(AutoQueueFilter(
        skipPhrases: _phrases.text.split('\n').map((p) => p.trim()).where((p) => p.isNotEmpty).toList(),
        minMinutes: int.tryParse(_min.text.trim()),
        maxMinutes: int.tryParse(_max.text.trim()),
      ));
      if (mounted) Navigator.of(context).pop(stored);
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _saving = false;
        _error = L.of(context)!.couldnt_save(e.toString().replaceFirst('Exception: ', ''));
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    InputDecoration deco(String label, {String? hint, String? helper, String? suffix}) => InputDecoration(
          labelText: label,
          hintText: hint,
          helperText: helper,
          suffixText: suffix,
          border: const OutlineInputBorder(),
          isDense: true,
        );
    Widget minutes(TextEditingController controller, String label) => Expanded(
          child: TextField(
            controller: controller,
            keyboardType: TextInputType.number,
            decoration: deco(label, suffix: l.unit_min),
          ),
        );

    return Padding(
      padding: EdgeInsets.fromLTRB(16, 0, 16, 16 + MediaQuery.of(context).viewInsets.bottom),
      child: SafeArea(
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Text(l.auto_queue_filter, style: theme.textTheme.titleLarge!.copyWith(fontWeight: FontWeight.bold)),
              const SizedBox(height: 4),
              Text(l.auto_queue_filter_description, style: theme.textTheme.bodySmall),
              const SizedBox(height: 16),
              TextField(
                controller: _phrases,
                minLines: 2,
                maxLines: 5,
                keyboardType: TextInputType.multiline,
                decoration: deco(
                  l.auto_queue_skip_phrases,
                  hint: l.auto_queue_skip_phrases_hint,
                  helper: l.auto_queue_skip_phrases_help,
                ),
              ),
              const SizedBox(height: 12),
              Row(children: [
                minutes(_min, l.shortest),
                const SizedBox(width: 12),
                minutes(_max, l.longest),
              ]),
              if (_error != null) ...[
                const SizedBox(height: 12),
                Text(_error!, style: TextStyle(color: theme.colorScheme.error)),
              ],
              const SizedBox(height: 12),
              FilledButton(
                onPressed: _saving ? null : _save,
                child: _saving
                    ? const SizedBox(width: 18, height: 18, child: CircularProgressIndicator(strokeWidth: 2))
                    : Text(l.save),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
