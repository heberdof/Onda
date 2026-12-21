# Onda

Tocador de música e vídeo para Linux. É o tocador padrão do KoemaOS e roda também em outras distribuições, pelo AppImage. O programa é `koema-onda`.

**Em construção.**

![O Onda no tema escuro, tocando uma música](docs/capturas/onda-escuro.png)

![O Onda no tema claro](docs/capturas/onda-claro.png)

## O que ele se propõe a fazer

- Tocar os arquivos de música e de vídeo do computador.
- Ter dois modos de som. No **modo compartilhado**, o do dia a dia, o som passa pela mistura do sistema. No **modo exclusivo**, o Onda fala direto com o aparelho de som e garante que cada amostra chega a ele com o valor que tem no arquivo; a garantia aparece na tela, e quando não dá para cumprir ele diz o motivo em vez de converter.
- Funcionar sozinho: esta pasta não depende de nenhum outro programa do KoemaOS para compilar.

Os termos estão em [`GLOSSARY.md`](GLOSSARY.md) e as decisões de projeto em [`docs/adr/`](docs/adr/).

## Instalar

- **KoemaOS:** o Onda vem no sistema, no pacote `koema-onda`.
- **Outras distribuições:** baixe o AppImage na [página de versões](../../releases), confira a soma (`sha256sum -c Onda-<versão>-x86_64.AppImage.sha256`), dê permissão de execução (`chmod +x Onda-<versão>-x86_64.AppImage`) e abra. Ele roda em Ubuntu 24.04, Debian 13, Fedora 40 ou mais novos, e em outras distribuições x86_64 com a biblioteca C 2.38 ou mais nova. O GTK e o GStreamer vão dentro dele; os drivers de vídeo, o som e as fontes são os do computador.

## Compilar e testar

É preciso: Rust 1.93 ou mais novo; GTK 4.22 ou mais novo; GStreamer 1.24 ou mais novo, com os conjuntos de plugins; a biblioteca do ALSA; gettext; `pkg-config`.

```
cargo build --locked
cargo test --locked
```

Os testes não tocam som, não abrem aparelho de som de verdade e não usam a rede.

A música das capturas é *Wake up, heroic figure*, de Komiku, do álbum *It's Time For Adventure! Vol 4*, em domínio público (CC0), tirada do Internet Archive.

## Licença

GPL-3.0 ou posterior. O texto está em [`LICENSE`](LICENSE).
