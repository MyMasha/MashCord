# Prompt de reprise MashCord

État au 27 décembre 2026. Copier le bloc ci-dessous à l'agent qui prend la suite. Mettre ce
fichier à jour à chaque fin de session, sans donnée personnelle : le dépôt est public.

---

Tu reprends **MashCord**, un client Discord natif non officiel en Rust/egui (Windows, Linux,
macOS). Réponds au propriétaire en français simple et court. Lis d'abord `AGENTS.md`, puis
seulement les docs utiles à la tâche.

## Où on en est

La v0.4.19 (PR [#25](https://github.com/MyMasha/MashCord/pull/25)) est publiée et ses fichiers sont
vérifiés. Vérifie l'état réel avant toute chose :

```sh
git fetch origin && git status --short && git log --oneline -5 origin/main
gh pr list --limit 10
gh release view --json tagName,publishedAt
```

Publier une version :

1. Fusionner dans `main` le changement de version. `prepare-release.yml` lance alors tous les tests et
   construit les fichiers en arrière-plan (environ 17 minutes, mesuré).
2. Quand ce contrôle est vert, pousser le tag `vX.Y.Z` sur ce même commit. `publish-assets.yml`
   publie les fichiers déjà vérifiés, sans rien compiler ; il s'arrête au bout de 5 minutes.

Un tag poussé trop tôt échoue tout de suite, sans rien publier : attendre le vert, puis relancer le job.

La v0.4.20 donne à chaque stream regardé son propre muet et son propre volume (`mix_lanes` dans
`apps/desktop/src/watch.rs`). Pas encore essayé avec deux vrais streams.

## Ce que contient la v0.4.19

| Sujet | Où |
| --- | --- |
| Reconnexion du vocal et du stream après un changement de réseau | `crates/discord-voice/src/transport.rs`, `apps/desktop/src/voice.rs`, `apps/desktop/src/screen.rs` |
| Déplacement par un modérateur, même vers un salon invisible | `crates/discord-gateway/src/voice.rs`, `crates/client-core/src/voice.rs` |
| Voix mono pleine bande, débit réglable, porte de bruit avec anticipation | `transport.rs`, `activity.rs`, `jitter.rs` |
| Débit du stream, retour sur le GPU, changement de source en direct | `video.rs`, `screen.rs`, `screen/capture_windows.rs` |
| Réglages vocaux et de stream réellement appliqués | `options.rs`, `attenuation.rs`, `crates/ui/src/voice.rs` |
| La mise à jour attend l'assistant 30 s au lieu de 2 s | `apps/desktop/src/updater/install.rs` |
| Journal des blocages de fenêtre d'au moins 250 ms | `record_stall` dans `apps/desktop/src/main.rs` |

Le comportement est décrit dans `docs/voice.md`, `docs/platform-support.md` et
`docs/storage-policy.md`.

## À faire ensuite

1. **Fenêtre figée quelques secondes au redémarrage** : signalé par le propriétaire, cause
   inconnue. Déjà mesuré : aucun blocage de plus de 105 ms avec `--demo`, même à 100 % de processeur ;
   la recherche des polices système prend 2 à 35 ms. Reste à voir avec un vrai compte. Demander
   au propriétaire d'activer le journal, de redémarrer, puis chercher `window stalled` dans
   `logs/mashcord.log`. Ne pas copier ni lire sa base locale sans son accord explicite.
2. **Essai dans un vrai appel Discord** : rien de la v0.4.19 n'y a été testé. À vérifier avec le
   propriétaire : changement de VPN en vocal, déplacement vers un salon privé, qualité de la voix,
   qualité et charge GPU/CPU du stream, changement de source en direct.
3. **Alerte RUSTSEC-2026-0724 (`zbus` 5.19.0, Linux, gravité moyenne)** : le contrôle `security`
   est rouge. Le correctif demande `zbus` 6.9.0 ou plus, alors que `ashpd`, `ksni`, `notify-rust`,
   `secret-service` et AccessKit utilisent encore la 5. Ne pas ajouter d'exception dans
   `.cargo/audit.toml` sans l'accord du propriétaire.
4. **CI macOS** : le job s'arrête à sa limite de 15 minutes sur certains passages.

Aussi en attente : signature des mises à jour, certificats macOS et tap Homebrew, site des paquets
Linux (404), espace en trop dans `SHA256SUMS.txt`, traductions incomplètes, anciennes PR ouvertes.

## À savoir

- Les versions 0.4.17 et 0.4.18 gardent l'attente de 2 s. Si leur mise à jour échoue avec « The update
  helper did not start », réessayer quand le PC est calme ou lancer `MashCord-Setup.exe`.
- Sous Windows, la compilation demande `libclang` : définir `LIBCLANG_PATH`. `CL=-MP12` accélère le C++.
- Contrôles : `cargo fmt --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`,
  puis `cargo xtask check`. Les exemples de `crates/discord-voice` incluent des modules de `src` par
  chemin : un exemple Linux cassé ne se voit pas sous Windows.
- Changer la version : `Cargo.toml`, `Cargo.lock`, `fuzz/Cargo.lock`, `packaging/macos/Info.plist` et
  `.github/release/notes/vX.Y.Z.md`. Pas de remplacement global dans les lockfiles : des crates
  externes peuvent porter le même numéro.
- Mesurer sur un PC calme : une compilation en parallèle fausse les temps de démarrage.
- Ne pas arrêter le MashCord du propriétaire. `release-assets/` est un dossier local, à ne pas commiter.

## Limites

Fusion, tag et release demandent une demande explicite du propriétaire (donnée pour la v0.4.19
seulement). Pas d'appel, de message ni de connexion Discord sans lui. Aucun identifiant, chemin
personnel ou adresse dans les commits, les PR ou ce fichier.
