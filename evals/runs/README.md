# Recorded runs

This directory holds recorded provider usage. CI reads only these files. It does not call a model and it does not use the network.

`README.md` and any file whose name starts with `_example-` are ignored. A run that counts has this path:

```text
evals/runs/<scenario-id>/<arm>-<n>.json
```

`<arm>` is `raw` or `esuna`. `<n>` is a positive integer. See `evals/README.md` for how to record an arm and for the JSON schema.
