# KILO Assistant

**Knowledge Interface for Local Operations**

_Mission knowledge. On demand._

KILO Assistant is a configurable knowledge assistant designed to help Airmen access authorized publications, local procedures, and organizational information through Signal. It brings essential knowledge into a familiar messaging interface, reducing the time spent searching manuals and locating routine information.

## Capabilities

- **Document intelligence:** Ask questions in plain language and receive answers with publication and page citations. When initial evidence is insufficient, KILO can research the indexed documents further.
- **Quick references:** Access approved procedures, checklists, interactive menus, and reference attachments without an AI model call.
- **Organizational directory:** Find configured local information, contacts, and supporting images through controlled directory access.
- **Access management:** Manage individual permissions and trusted groups for restricted features.
- **Configurable shop profiles:** Adapt the assistant to different Air Force specialties and organizations without changing the application code.

## Built for local operations

KILO is written in Rust and designed for self-hosted deployment, with a local SQLite document index and configurable AI providers. Ground Transportation is its first implementation; the same application can support other shops and squadrons using their own approved documents, terminology, and profiles.

KILO supports operational decision-making; it does not replace official publications, qualified personnel, or established approval processes. Deployments must use information authorized for their messaging platform and configured AI provider.

## Documentation

Explore the [shop profile guide](profiles/README.md) and [example profile](profiles/example/) to see how KILO can be adapted to your organization.
