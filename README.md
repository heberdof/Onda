# Onda

Tocador de música e vídeo para Linux. É o tocador padrão do KoemaOS e roda também em outras distribuições, pelo AppImage. O programa é `koema-onda`.

**Em construção.**

[English below](#english)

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

## Licença

GPL-3.0 ou posterior. O texto está em [`LICENSE`](LICENSE).

A música das capturas é *Wake up, heroic figure*, de Komiku, do álbum *It's Time For Adventure! Vol 4*, em domínio público (CC0), tirada do Internet Archive.

---

<details id="english">
<summary><strong>English</strong></summary>

## Onda

A music and video player for Linux. It is the default player of KoemaOS and also runs on other distributions, through the AppImage. The program is `koema-onda`.

**Under construction.**

### What it sets out to do

- Play the music and video files on the computer.
- Have two sound modes. In the **shared mode**, the everyday one, the sound goes through the system's mix. In the **exclusive mode**, Onda talks straight to the sound device and makes sure every sample reaches it with the value it has in the file; the guarantee shows on screen, and when it cannot be kept, Onda says why instead of converting.
- Stand on its own: this folder depends on no other KoemaOS program to build.

The terms are in [`GLOSSARY.md`](GLOSSARY.md) and the design decisions in [`docs/adr/`](docs/adr/) (in Portuguese).

### Installing

- **KoemaOS:** Onda comes with the system, in the `koema-onda` package.
- **Other distributions:** download the AppImage from the [releases page](../../releases), check the sum (`sha256sum -c Onda-<version>-x86_64.AppImage.sha256`), make it executable (`chmod +x Onda-<version>-x86_64.AppImage`) and open it. It runs on Ubuntu 24.04, Debian 13, Fedora 40 or newer, and on other x86_64 distributions with the C library 2.38 or newer. GTK and GStreamer go inside it; the graphics drivers, the sound and the fonts are the computer's own.

### Building and testing

You need: Rust 1.93 or newer; GTK 4.22 or newer; GStreamer 1.24 or newer, with the plugin sets; the ALSA library; gettext; `pkg-config`.

```
cargo build --locked
cargo test --locked
```

The tests play no sound, open no real sound device and use no network.

### Licence

GPL-3.0 or later. The text is in [`LICENSE`](LICENSE).

The music in the screenshots is *Wake up, heroic figure* by Komiku, from the album *It's Time For Adventure! Vol 4*, in the public domain (CC0), from the Internet Archive.

</details>
